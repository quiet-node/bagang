use super::{ConnectionState, UnreadableTime};
use crate::plaid::PlaidCode;
use crate::plaid::tests::{ACCESS_TOKEN, Reply, access_token, fixture, serve};

#[tokio::test]
async fn accounts_carry_the_institution_and_the_last_digits_as_plaid_reports_them() {
    let fake = serve(vec![Reply::ok(fixture("accounts_get.json"))]).await;
    let accounts = fake.client().accounts(&access_token()).await.unwrap();
    assert_eq!(accounts.item_id, "item-placeholder-1");
    assert_eq!(
        accounts.institution_name.as_deref(),
        Some("Placeholder Bank")
    );
    let found: Vec<(&str, &str, Option<&str>)> = accounts
        .accounts
        .iter()
        .map(|account| {
            (
                account.account_id.as_str(),
                account.name.as_str(),
                account.mask.as_deref(),
            )
        })
        .collect();
    assert_eq!(
        found,
        [
            ("account-checking-1", "Checking", Some("0000")),
            ("account-card-1", "Credit Card", None),
        ]
    );
    let requests = fake.requests();
    assert_eq!(requests[0].path, "/accounts/get");
    assert_eq!(requests[0].body["access_token"], ACCESS_TOKEN);
}

#[tokio::test]
async fn accounts_with_no_institution_are_read() {
    let mut body: serde_json::Value = serde_json::from_str(&fixture("accounts_get.json")).unwrap();
    body["item"]["institution_id"] = serde_json::Value::Null;
    body["item"]
        .as_object_mut()
        .unwrap()
        .remove("institution_name");
    let fake = serve(vec![Reply::ok(body.to_string())]).await;
    let accounts = fake.client().accounts(&access_token()).await.unwrap();
    assert_eq!(accounts.institution_name, None);
}

async fn state_of(name: &str) -> ConnectionState {
    let fake = serve(vec![Reply::ok(fixture(name))]).await;
    let state = fake
        .client()
        .connection_state(&access_token())
        .await
        .unwrap()
        .state;
    let requests = fake.requests();
    assert_eq!(requests[0].path, "/item/get");
    assert_eq!(requests[0].body["access_token"], ACCESS_TOKEN);
    state
}

#[tokio::test]
async fn the_state_of_a_connection_is_read() {
    assert_eq!(
        state_of("item_get_healthy.json").await,
        ConnectionState::Healthy
    );
    assert_eq!(
        state_of("item_get_login_required.json").await,
        ConnectionState::NeedsRepair
    );
    assert_eq!(
        state_of("item_get_other_error.json").await,
        ConnectionState::Failing {
            code: PlaidCode::parse("INSTITUTION_DOWN")
        }
    );
}

#[tokio::test]
async fn a_refused_grant_of_access_is_a_state_that_needs_repair() {
    assert_eq!(
        state_of("item_get_access_not_granted.json").await,
        ConnectionState::NeedsRepair
    );
}

#[tokio::test]
async fn a_locked_or_unfinished_login_is_a_failing_state_that_needs_no_repair() {
    for (file, code) in [
        ("item_get_locked.json", "ITEM_LOCKED"),
        (
            "item_get_insufficient_credentials.json",
            "INSUFFICIENT_CREDENTIALS",
        ),
    ] {
        assert_eq!(
            state_of(file).await,
            ConnectionState::Failing {
                code: PlaidCode::parse(code)
            },
            "{file}"
        );
    }
}

#[tokio::test]
async fn removing_a_connection_sends_its_token() {
    let fake = serve(vec![Reply::ok(fixture("item_remove.json"))]).await;
    fake.client().remove(&access_token()).await.unwrap();
    let requests = fake.requests();
    assert_eq!(requests[0].path, "/item/remove");
    assert_eq!(requests[0].body["access_token"], ACCESS_TOKEN);
}

#[tokio::test]
async fn the_time_consent_ends_is_read_and_an_unreadable_time_is_told_apart_from_none() {
    for (time, expected) in [
        (serde_json::Value::Null, Ok(None)),
        (
            "2026-12-30T00:00:00Z".into(),
            Ok(Some("2026-12-30T00:00:00Z".parse().unwrap())),
        ),
        ("2026-12-30T00:00:00".into(), Err(UnreadableTime)),
        ("not a time".into(), Err(UnreadableTime)),
    ] {
        let mut body: serde_json::Value =
            serde_json::from_str(&fixture("item_get_healthy.json")).unwrap();
        body["item"]["consent_expiration_time"] = time;
        let fake = serve(vec![Reply::ok(body.to_string())]).await;
        let item = fake
            .client()
            .connection_state(&access_token())
            .await
            .unwrap();
        assert_eq!(item.state, ConnectionState::Healthy);
        assert_eq!(item.consent_expires_at, expected);
    }
}

#[tokio::test]
async fn the_last_time_plaid_reached_the_bank_is_read_and_no_time_never_fails_the_read() {
    let updated = |time: serde_json::Value| serde_json::json!({"transactions": {"last_successful_update": time, "last_failed_update": "2026-12-09T10:06:00Z"}});
    for (status, expected) in [
        (
            Some(updated("2026-12-08T10:06:00Z".into())),
            Ok(Some("2026-12-08T10:06:00Z".parse().unwrap())),
        ),
        (Some(updated(serde_json::Value::Null)), Ok(None)),
        (Some(serde_json::json!({"transactions": {}})), Ok(None)),
        (Some(serde_json::json!({"transactions": null})), Ok(None)),
        (Some(serde_json::json!({})), Ok(None)),
        (Some(serde_json::json!("another form")), Ok(None)),
        (Some(serde_json::Value::Null), Ok(None)),
        (None, Ok(None)),
        (
            Some(updated("2026-12-08T10:06:00".into())),
            Err(UnreadableTime),
        ),
        (Some(updated("not a time".into())), Err(UnreadableTime)),
        (Some(updated(1_765_188_360.into())), Err(UnreadableTime)),
    ] {
        let mut body: serde_json::Value =
            serde_json::from_str(&fixture("item_get_healthy.json")).unwrap();
        body["item"]["consent_expiration_time"] = "2026-12-30T00:00:00Z".into();
        match &status {
            Some(status) => body["status"] = status.clone(),
            None => drop(body.as_object_mut().unwrap().remove("status")),
        }
        let fake = serve(vec![Reply::ok(body.to_string())]).await;
        let item = fake
            .client()
            .connection_state(&access_token())
            .await
            .unwrap();
        assert_eq!(item.provider_reached_at, expected, "{status:?}");
        assert_eq!(item.state, ConnectionState::Healthy, "{status:?}");
        assert_eq!(
            item.consent_expires_at,
            Ok(Some("2026-12-30T00:00:00Z".parse().unwrap())),
            "{status:?}"
        );
    }
}
