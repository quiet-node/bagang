use super::{History, Skipped, read_page};
use crate::money::Cents;
use crate::plaid::PlaidError;
use crate::plaid::tests::{
    ACCESS_TOKEN, Reply, access_token, assert_no_secret, everything_printed, fixture, serve,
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

#[test]
fn a_transaction_not_in_us_dollars_is_skipped_and_counted() {
    for currency in [r#""EUR""#, r#""usd""#, "null"] {
        let page = read_page(page_with("12.345", currency).as_bytes()).unwrap();
        assert!(page.added.is_empty(), "{currency}");
        assert_eq!(
            page.skipped,
            Skipped {
                not_usd: 1,
                unreadable: 0
            },
            "{currency}"
        );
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
