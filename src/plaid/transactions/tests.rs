use super::{History, Refusal, Refused, Skipped, read_page};
use crate::money::Cents;
use crate::plaid::PlaidError;
use crate::plaid::tests::{
    ACCESS_TOKEN, Reply, access_token, assert_no_secret, everything_printed, fixture, page_of,
    serve,
};
use jiff::civil::date;
use proptest::prelude::*;

/// A page holding one added transaction whose `amount` and `iso_currency_code` are the given JSON texts.
fn page_with(amount: &str, currency: &str) -> String {
    format!(
        r#"{{"added": [{{"transaction_id": "transaction-9", "account_id": "account-checking-1", "amount": {amount}, "iso_currency_code": {currency}, "unofficial_currency_code": null, "date": "2026-12-01", "authorized_date": null, "name": "SHOP", "pending": false, "pending_transaction_id": null}}], "modified": [], "removed": [], "next_cursor": "cursor-9", "has_more": false, "transactions_update_status": "HISTORICAL_UPDATE_COMPLETE"}}"#
    )
}

/// The amount read from a one-transaction page, or the skip counts when it was skipped.
fn read_amount(amount: &str) -> Result<Cents, Skipped> {
    let page = read_page(page_with(amount, r#""USD""#).as_bytes()).unwrap();
    match page.added.as_slice() {
        [transaction] => Ok(transaction.amount),
        [] => Err(page.skipped),
        more => panic!("{more:?}"),
    }
}

/// The fields of a transaction the engine uses, in order.
type Row<'a> = (
    &'a str,
    &'a str,
    i64,
    jiff::civil::Date,
    Option<jiff::civil::Date>,
    bool,
    Option<&'a str>,
    &'a str,
);

/// Writes a count of cents as decimal text with two decimal places, in integer steps only.
fn two_places(count: i64) -> String {
    let magnitude = count.unsigned_abs();
    let sign = if count < 0 { "-" } else { "" };
    format!("{sign}{}.{:02}", magnitude / 100, magnitude % 100)
}

#[test]
fn a_page_is_read_with_amounts_exact_and_the_sign_as_plaid_sends_it() {
    let page = read_page(fixture("transactions_sync_page_1.json").as_bytes()).unwrap();
    let added: Vec<Row<'_>> = page
        .added
        .iter()
        .map(|t| {
            (
                t.transaction_id.as_str(),
                t.account_id.as_str(),
                t.amount.count(),
                t.date,
                t.authorized_date,
                t.pending,
                t.pending_transaction_id.as_deref(),
                t.description.as_received(),
            )
        })
        .collect();
    assert_eq!(
        added,
        [
            (
                "transaction-1",
                "account-checking-1",
                7210,
                date(2026, 11, 30),
                Some(date(2026, 11, 29)),
                false,
                Some("transaction-0"),
                "GROCERY STORE 1700",
            ),
            (
                "transaction-2",
                "account-checking-1",
                -150_000,
                date(2026, 12, 1),
                None,
                false,
                None,
                "PAYROLL DEPOSIT",
            ),
            (
                "transaction-3",
                "account-checking-1",
                2834,
                date(2026, 12, 2),
                None,
                true,
                None,
                "COFFEE SHOP",
            ),
        ]
    );
    assert_eq!(page.modified.len(), 1);
    assert_eq!(page.modified[0].transaction_id, "transaction-4");
    assert_eq!(page.modified[0].amount, Cents::new(422));
    assert_eq!(page.removed.len(), 1);
    assert_eq!(page.removed[0].transaction_id, "transaction-0");
    assert_eq!(page.skipped, Skipped::default());
    assert_eq!(page.next_cursor, "cursor-placeholder-2");
    assert!(page.has_more);
    assert_eq!(page.history, History::Loading);
}

#[test]
fn amounts_are_read_from_their_text_exactly() {
    for (text, count) in [
        ("72.1", 7210),
        ("-4.22", -422),
        ("1000", 100_000),
        ("0.05", 5),
        ("0", 0),
        ("-0.0", 0),
        ("92233720368547758.07", i64::MAX),
        ("-92233720368547758.08", i64::MIN),
    ] {
        assert_eq!(read_amount(text), Ok(Cents::new(count)), "{text}");
    }
}

#[test]
fn an_amount_that_is_not_exact_cents_is_skipped_and_counted_never_rounded() {
    for text in [
        "12.345",
        "0.001",
        "1e3",
        "1.5E2",
        "\"12.00\"",
        "null",
        "true",
        "92233720368547758.08",
        "100000000000000000000",
    ] {
        assert_eq!(
            read_amount(text),
            Err(Skipped {
                not_usd: 0,
                unreadable: 1
            }),
            "{text}"
        );
    }
}

/// A transaction in another currency, with no currency code, or with an unofficial one only is refused as not in US dollars. The refusal keeps its identifier and its date, and neither its amount nor its account (ADR-0023 decisions 25 and 36).
#[test]
fn a_transaction_not_in_us_dollars_is_refused_with_its_identifier_and_date_only() {
    let missing = page_with("12.34", "null").replace(r#""iso_currency_code": null, "#, "");
    let unofficial = page_with("12.34", "null").replace(
        r#""unofficial_currency_code": null"#,
        r#""unofficial_currency_code": "BTC""#,
    );
    let mut bodies = vec![missing, unofficial];
    for currency in [r#""EUR""#, r#""usd""#, "null"] {
        bodies.push(page_with("12.345", currency));
    }
    for body in bodies {
        let page = read_page(body.as_bytes()).unwrap();
        assert!(page.added.is_empty(), "{body}");
        assert_eq!(page.refused, [not_usd(Some(date(2026, 12, 1)))], "{body}");
        assert_eq!(
            page.skipped,
            Skipped {
                not_usd: 1,
                unreadable: 0
            },
            "{body}"
        );
    }
}

/// The refusal of the transaction of [`page_with`] when it is not in US dollars.
fn not_usd(date: Option<jiff::civil::Date>) -> Refusal {
    Refusal {
        transaction_id: Some("transaction-9".to_owned()),
        account_id: None,
        amount_text: None,
        date,
        reason: Refused::NotUsd,
    }
}

#[test]
fn a_transaction_missing_a_field_the_engine_uses_is_skipped_and_counted() {
    let page = fixture("transactions_sync_page_1.json");
    let mut body: serde_json::Value = serde_json::from_str(&page).unwrap();
    let added = body["added"].as_array_mut().unwrap();
    added[0].as_object_mut().unwrap().remove("transaction_id");
    added[1]["date"] = serde_json::json!("01/12/2026");
    added[2]["name"] = serde_json::json!(7);
    body["modified"][0]["authorized_date"] = serde_json::json!("yesterday");
    let page = read_page(body.to_string().as_bytes()).unwrap();
    assert!(page.added.is_empty());
    assert!(page.modified.is_empty());
    assert_eq!(
        page.skipped,
        Skipped {
            not_usd: 0,
            unreadable: 4
        }
    );
    let kept: Vec<(Option<&str>, Option<jiff::civil::Date>)> = page
        .refused
        .iter()
        .map(|refusal| (refusal.transaction_id.as_deref(), refusal.date))
        .collect();
    assert_eq!(
        kept,
        [
            (None, Some(date(2026, 11, 30))),
            (Some("transaction-2"), None),
            (Some("transaction-3"), Some(date(2026, 12, 2))),
            (Some("transaction-4"), Some(date(2026, 11, 28))),
        ]
    );
    assert!(
        page.refused
            .iter()
            .all(|refusal| refusal.reason == Refused::Unreadable)
    );
}

/// A refused transaction keeps what could be read of it, so it is never lost past the bookmark: its identifier, its account, its amount exactly as the bank wrote the number, its date, and why it was refused (ADR-0023 decision 36). It keeps no description.
#[test]
fn a_refused_transaction_keeps_what_could_be_read_of_it() {
    let read = |amount: &str| -> Refusal {
        let page = read_page(page_with(amount, r#""USD""#).as_bytes()).unwrap();
        assert!(page.added.is_empty(), "{amount}");
        match <[Refusal; 1]>::try_from(page.refused) {
            Ok([refusal]) => refusal,
            Err(more) => panic!("{amount}: {more:?}"),
        }
    };
    assert_eq!(
        read("12.345"),
        Refusal {
            transaction_id: Some("transaction-9".to_owned()),
            account_id: Some("account-checking-1".to_owned()),
            amount_text: Some("12.345".to_owned()),
            date: Some(date(2026, 12, 1)),
            reason: Refused::MoreThanTwoDecimals,
        }
    );
    for (amount, text, reason) in [
        ("-0.001", Some("-0.001"), Refused::MoreThanTwoDecimals),
        ("1e3", Some("1e3"), Refused::Unreadable),
        ("1.5E2", Some("1.5E2"), Refused::Unreadable),
        (
            "92233720368547758.08",
            Some("92233720368547758.08"),
            Refused::Unreadable,
        ),
        (r#""12.00""#, None, Refused::Unreadable),
        ("null", None, Refused::Unreadable),
        ("true", None, Refused::Unreadable),
        ("[1]", None, Refused::Unreadable),
        (
            "1234567890123456789012345678901234567890.5",
            None,
            Refused::Unreadable,
        ),
    ] {
        let refusal = read(amount);
        assert_eq!(
            (refusal.amount_text.as_deref(), refusal.reason),
            (text, reason),
            "{amount}"
        );
    }
    let printed = format!("{:?}", read("12.345"));
    assert!(!printed.contains("SHOP"), "{printed}");
}

/// A transaction whose currency cannot be read is refused as unreadable, while one plainly in another currency is refused as not in US dollars, also when its date cannot be read (ADR-0023 decision 25).
#[test]
fn a_currency_that_cannot_be_read_is_unreadable_and_another_currency_is_not_in_us_dollars() {
    let page = read_page(page_with("12.34", "7").as_bytes()).unwrap();
    assert_eq!(page.refused.len(), 1);
    assert_eq!(page.refused[0].reason, Refused::Unreadable);
    let unreadable_euros = page_with("12.34", r#""EUR""#).replace("2026-12-01", "01/12/2026");
    let page = read_page(unreadable_euros.as_bytes()).unwrap();
    assert_eq!(page.refused, [not_usd(None)]);
    assert_eq!(page.skipped.not_usd, 1);
}

/// A transaction with a field of the wrong type is refused as not in US dollars when its currency is missing, null or another currency, and as unreadable when its currency is US dollars (ADR-0023 decision 25).
#[test]
fn a_malformed_transaction_is_not_in_us_dollars_in_another_or_no_currency_and_else_unreadable() {
    let malformed = |currency: &str| {
        page_with("12.34", currency).replace(r#""pending": false"#, r#""pending": "no""#)
    };
    let missing = malformed("null").replace(r#""iso_currency_code": null, "#, "");
    for body in [malformed(r#""EUR""#), malformed("null"), missing] {
        let page = read_page(body.as_bytes()).unwrap();
        assert_eq!(page.refused, [not_usd(Some(date(2026, 12, 1)))], "{body}");
        assert_eq!(page.skipped.not_usd, 1, "{body}");
    }
    let page = read_page(malformed(r#""USD""#).as_bytes()).unwrap();
    assert_eq!(page.refused.len(), 1);
    assert_eq!(page.refused[0].reason, Refused::Unreadable);
    assert_eq!(page.skipped.not_usd, 0);
}

/// A transaction that is not a JSON object is refused with nothing read of it.
#[test]
fn a_transaction_that_is_not_an_object_is_refused_with_nothing_read() {
    let body = r#"{"added": [7, "x"], "modified": [], "removed": [], "next_cursor": "c", "has_more": false, "transactions_update_status": null}"#;
    let page = read_page(body.as_bytes()).unwrap();
    assert_eq!(page.refused.len(), 2);
    for (place, refusal) in page.refused.iter().enumerate() {
        assert_eq!(
            (
                &refusal.transaction_id,
                &refusal.account_id,
                &refusal.amount_text,
                &refusal.date
            ),
            (&None, &None, &None, &None),
            "{place}"
        );
    }
}

#[test]
fn a_page_without_its_bookmark_or_removals_cannot_be_read() {
    let page = fixture("transactions_sync_page_1.json");
    for field in ["next_cursor", "has_more", "removed", "added"] {
        let mut body: serde_json::Value = serde_json::from_str(&page).unwrap();
        body.as_object_mut().unwrap().remove(field);
        let error = read_page(body.to_string().as_bytes()).unwrap_err();
        assert!(
            matches!(error, PlaidError::Unreadable),
            "{field}: {error:?}"
        );
    }
}

#[test]
fn the_history_is_complete_only_when_plaid_says_so() {
    for (status, history) in [
        ("\"HISTORICAL_UPDATE_COMPLETE\"", History::Complete),
        ("\"INITIAL_UPDATE_COMPLETE\"", History::Loading),
        ("\"NOT_READY\"", History::Loading),
        ("\"TRANSACTIONS_UPDATE_STATUS_UNKNOWN\"", History::Loading),
        ("\"A_STATUS_ADDED_LATER\"", History::Loading),
        ("null", History::Loading),
    ] {
        let body = page_with("1", r#""USD""#).replace("\"HISTORICAL_UPDATE_COMPLETE\"", status);
        assert_eq!(
            read_page(body.as_bytes()).unwrap().history,
            history,
            "{status}"
        );
    }
}

#[test]
fn bank_text_in_a_page_that_cannot_be_read_is_never_printed() {
    let body = r#"{"added": [], "modified": [], "removed": [{"transaction_id": 5}], "next_cursor": "sentinel-bank-text", "has_more": "sentinel-access-token"}"#;
    let error = read_page(body.as_bytes()).unwrap_err();
    assert_no_secret(&everything_printed(&error));
}

#[tokio::test]
async fn every_page_of_an_update_is_fetched_and_held_together() {
    let fake = serve(vec![
        Reply::ok(fixture("transactions_sync_page_1.json")),
        Reply::ok(fixture("transactions_sync_page_2.json")),
    ])
    .await;
    let changes = fake
        .client()
        .fetch_changes(&access_token(), "cursor-placeholder-1")
        .await
        .unwrap();
    let added: Vec<&str> = changes
        .added
        .iter()
        .map(|t| t.transaction_id.as_str())
        .collect();
    assert_eq!(
        added,
        [
            "transaction-1",
            "transaction-2",
            "transaction-3",
            "transaction-5"
        ]
    );
    assert_eq!(changes.modified.len(), 1);
    assert_eq!(changes.removed.len(), 1);
    assert_eq!(changes.cursor, "cursor-placeholder-3");
    assert_eq!(changes.history, History::Complete);
    assert_eq!(changes.skipped, Skipped::default());
    assert!(changes.refused.is_empty());

    let requests = fake.requests();
    let sent: Vec<(&str, &serde_json::Value, &serde_json::Value)> = requests
        .iter()
        .map(|r| (r.path.as_str(), &r.body["cursor"], &r.body["count"]))
        .collect();
    assert_eq!(
        sent,
        [
            (
                "/transactions/sync",
                &serde_json::json!("cursor-placeholder-1"),
                &serde_json::json!(500)
            ),
            (
                "/transactions/sync",
                &serde_json::json!("cursor-placeholder-2"),
                &serde_json::json!(500)
            ),
        ]
    );
    assert!(
        requests
            .iter()
            .all(|r| r.body["access_token"] == ACCESS_TOKEN)
    );
}

/// The later page decides about each identifier it sends in readable form or removes, so nothing an earlier page said about it is left. A refused copy leaves what the earlier page said, and a refusal without an identifier always stays.
#[tokio::test]
async fn a_later_page_replaces_what_earlier_pages_said_about_the_identifiers_it_names() {
    let first = page_of(
        &[("a-1", "1.00"), ("r-1", "2.001")],
        &[("m-1", "3.00"), ("no-id", "4.001")],
        &["x-1", "x-2"],
        "cursor-2",
        true,
    )
    .replace(r#""transaction_id": "no-id", "#, "");
    let second = page_of(
        &[("r-1", "2.00"), ("x-1", "5.00")],
        &[("a-1", "1.001")],
        &["m-1"],
        "cursor-3",
        false,
    );
    let fake = serve(vec![Reply::ok(first), Reply::ok(second)]).await;
    let changes = fake
        .client()
        .fetch_changes(&access_token(), "cursor-1")
        .await
        .unwrap();
    let added: Vec<_> = changes
        .added
        .iter()
        .map(|sent| (sent.transaction_id.as_str(), sent.amount.count()))
        .collect();
    assert_eq!(added, [("a-1", 100), ("r-1", 200), ("x-1", 500)]);
    assert!(changes.modified.is_empty(), "{:?}", changes.modified);
    let removed: Vec<_> = changes
        .removed
        .iter()
        .map(|removed| removed.transaction_id.as_str())
        .collect();
    assert_eq!(removed, ["x-2", "m-1"]);
    let refused: Vec<_> = changes
        .refused
        .iter()
        .map(|refusal| refusal.transaction_id.as_deref())
        .collect();
    assert_eq!(refused, [None, Some("a-1")]);
    assert_eq!(changes.skipped.unreadable, 3);
}

/// Beside the changes, the last copy of each identifier that the update leaves removed is kept: `b` was changed on the page that removed it, `c` was removed on a later page, and `f` was removed once more. `d` was sent again, and `x` was never sent. A copy for an unknown account is not kept.
#[tokio::test]
async fn joining_the_pages_keeps_the_last_copy_of_what_the_update_sent_and_withdrew() {
    let pages = || {
        let first = page_of(
            &[("b", "1.00"), ("c", "3.00"), ("d", "4.00"), ("f", "6.00")],
            &[("b", "2.00")],
            &["b", "d", "f"],
            "cursor-2",
            true,
        );
        let second = page_of(
            &[("d", "5.00"), ("e", "7.00")],
            &[],
            &["c", "f", "x"],
            "cursor-3",
            false,
        );
        vec![Reply::ok(first), Reply::ok(second)]
    };
    for (known, kept) in [
        (true, &[("f", 600), ("b", 200), ("c", 300)][..]),
        (false, &[]),
    ] {
        let fake = serve(pages()).await;
        let update = fake
            .client()
            .fetch_update(&access_token(), "cursor-1")
            .await
            .unwrap();
        let (changes, withdrawn) = update.join(|_| known);
        let withdrawn: Vec<_> = withdrawn
            .iter()
            .map(|sent| (sent.transaction_id.as_str(), sent.amount.count()))
            .collect();
        assert_eq!(withdrawn, kept);
        let added: Vec<_> = changes
            .added
            .iter()
            .map(|sent| sent.transaction_id.as_str())
            .collect();
        assert_eq!(added, ["d", "e"]);
    }
}

#[tokio::test]
async fn the_first_fetch_sends_no_cursor() {
    let fake = serve(vec![Reply::ok(fixture("transactions_sync_empty.json"))]).await;
    let changes = fake
        .client()
        .fetch_changes(&access_token(), "")
        .await
        .unwrap();
    assert!(changes.added.is_empty());
    assert_eq!(changes.cursor, "");
    assert_eq!(changes.history, History::Loading);
    let requests = fake.requests();
    assert!(requests[0].body.get("cursor").is_none());
}

#[tokio::test]
async fn a_failure_partway_returns_the_error_and_no_pages() {
    let fake = serve(vec![
        Reply::ok(fixture("transactions_sync_page_1.json")),
        Reply::status(400, fixture("error_item_login_required.json")),
    ])
    .await;
    let error = fake
        .client()
        .fetch_changes(&access_token(), "cursor-placeholder-1")
        .await
        .unwrap_err();
    assert!(matches!(error, PlaidError::LoginRequired), "{error:?}");
    assert_eq!(fake.requests().len(), 2);
}

#[tokio::test]
async fn a_page_that_repeats_its_cursor_ends_the_update_as_unreadable() {
    let stuck = fixture("transactions_sync_page_1.json")
        .replace("cursor-placeholder-2", "cursor-placeholder-1");
    let fake = serve(vec![Reply::ok(stuck)]).await;
    let error = fake
        .client()
        .fetch_changes(&access_token(), "cursor-placeholder-1")
        .await
        .unwrap_err();
    assert!(matches!(error, PlaidError::Unreadable), "{error:?}");
}

proptest! {
    #![proptest_config(crate::proptest_cases::config(256))]
    #[test]
    fn any_amount_in_cents_is_read_exactly(count in any::<i64>()) {
        prop_assert_eq!(read_amount(&two_places(count)), Ok(Cents::new(count)));
    }

    #[test]
    fn more_than_two_decimal_places_is_skipped(count in any::<i64>(), extra in "[0-9]{1,6}") {
        let text = format!("{}{extra}", two_places(count));
        prop_assert_eq!(read_amount(&text), Err(Skipped { not_usd: 0, unreadable: 1 }));
    }
}

/// Each page of an update can hold corrections of purchases the bookmark is about to move past, so those of a later page are kept too: otherwise the purchase would keep its old amount for good.
#[tokio::test]
async fn an_accepted_correction_on_every_page_of_an_update_is_kept() {
    let fake = serve(vec![
        Reply::ok(page_of(&[], &[("m-1", "3.00")], &[], "cursor-2", true)),
        Reply::ok(page_of(&[], &[("m-2", "5.25")], &[], "cursor-3", false)),
    ])
    .await;
    let changes = fake
        .client()
        .fetch_changes(&access_token(), "cursor-1")
        .await
        .unwrap();
    let corrected: Vec<(&str, i64)> = changes
        .modified
        .iter()
        .map(|t| (t.transaction_id.as_str(), t.amount.count()))
        .collect();
    assert_eq!(corrected, [("m-1", 300), ("m-2", 525)]);
    assert_eq!(changes.cursor, "cursor-3");
}

#[test]
fn a_description_is_read_with_its_spaces_and_control_characters_as_sent() {
    let text = "  CAFE   12\t\u{1b}[31m SHOP  ";
    let body =
        page_with("12.34", r#""USD""#).replace(r#""SHOP""#, &serde_json::json!(text).to_string());
    let page = read_page(body.as_bytes()).unwrap();
    assert_eq!(page.added.len(), 1);
    assert_eq!(page.added[0].description.as_received(), text);
}
