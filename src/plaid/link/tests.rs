use super::{ADDRESS_LIFETIME_SECONDS, SessionKind, SessionResult};
use crate::plaid::tests::{
    ACCESS_TOKEN, Reply, access_token, assert_no_secret, everything_printed, finished_session,
    fixture, serve, successes_without_a_token,
};
use crate::secret::Secret;

#[tokio::test]
async fn a_connect_session_is_hosted_and_asks_for_730_days_of_transactions() {
    let fake = serve(vec![Reply::ok(fixture("link_token_create.json"))]).await;
    let session = fake
        .client()
        .create_session(SessionKind::Connect, at("2026-12-08T10:00:00Z"))
        .await
        .unwrap();
    assert_eq!(session.link_token.expose(), "link-token-placeholder-1");
    assert_eq!(
        session.url.expose(),
        "https://hosted.plaid.example/link/placeholder-1"
    );
    assert_eq!(
        session.expires_at,
        "2026-12-08T10:30:00Z".parse::<jiff::Timestamp>().unwrap()
    );
    assert_no_secret(&format!("{session:?}"));
    assert!(!format!("{session:?}").contains("placeholder"));

    let requests = fake.requests();
    let request = &requests[0];
    assert_eq!(request.path, "/link/token/create");
    let body = &request.body;
    assert_eq!(body["products"], serde_json::json!(["transactions"]));
    assert_eq!(body["transactions"]["days_requested"], 730);
    assert_eq!(
        body["hosted_link"],
        serde_json::json!({"url_lifetime_seconds": ADDRESS_LIFETIME_SECONDS})
    );
    assert_eq!(body["country_codes"], serde_json::json!(["US"]));
    assert_eq!(body["language"], "en");
    assert_eq!(body["client_name"], "Bagang");
    assert!(body["user"]["client_user_id"].is_string());
    assert!(body.get("access_token").is_none());
}

#[tokio::test]
async fn a_repair_session_opens_the_existing_connection_in_update_mode() {
    let fake = serve(vec![Reply::ok(fixture("link_token_create.json"))]).await;
    let token = access_token();
    fake.client()
        .create_session(
            SessionKind::Repair {
                access_token: &token,
            },
            at("2026-12-08T10:00:00Z"),
        )
        .await
        .unwrap();
    let requests = fake.requests();
    let body = &requests[0].body;
    assert_eq!(body["access_token"], ACCESS_TOKEN);
    assert_eq!(
        body["hosted_link"],
        serde_json::json!({"url_lifetime_seconds": ADDRESS_LIFETIME_SECONDS})
    );
    assert!(body.get("products").is_none());
    assert!(body.get("transactions").is_none());
}

#[tokio::test]
async fn a_session_with_no_hosted_address_cannot_be_read() {
    let fake = serve(vec![Reply::ok(
        r#"{"link_token": "sentinel-link", "expiration": "2026-12-08T10:30:00Z", "request_id": "r"}"#,
    )])
    .await;
    let error = fake
        .client()
        .create_session(SessionKind::Connect, at("2026-12-08T10:00:00Z"))
        .await
        .unwrap_err();
    assert!(
        matches!(error, crate::plaid::PlaidError::Unreadable),
        "{error:?}"
    );
    assert_no_secret(&everything_printed(&error));
}

#[tokio::test]
async fn a_hosted_address_that_is_not_a_plain_https_address_cannot_be_read() {
    for address in [
        "https://sentinel.example/\\u001b[2J",
        "https://sentinel.example/\\u0007",
        "https://sentinel.example/\\r\\nnext line",
        "https://sentinel.example/\\u007f",
        "https://sentinel.example/\\u009b2J",
        "https://sentinel.example/\\u202e",
        "https://sentinel.example/a b",
        "http://sentinel.example/link",
        "HTTPS://sentinel.example/link",
        "javascript:sentinel",
        "sentinel",
        "https://",
        "",
    ] {
        let fake = serve(vec![Reply::ok(
            fixture("link_token_create.json")
                .replace("https://hosted.plaid.example/link/placeholder-1", address),
        )])
        .await;
        let error = fake
            .client()
            .create_session(SessionKind::Connect, at("2026-12-08T10:00:00Z"))
            .await
            .expect_err(address);
        assert!(
            matches!(error, crate::plaid::PlaidError::Unreadable),
            "{address}: {error:?}"
        );
        assert_no_secret(&everything_printed(&error));
    }
}

fn at(time: &str) -> jiff::Timestamp {
    time.parse().unwrap()
}

/// The `expires_at` of a session Plaid creates with link token expiration `expiration`, created at `now`.
async fn expiry_of(expiration: &str, now: &str) -> jiff::Timestamp {
    let fake = serve(vec![Reply::ok(
        fixture("link_token_create.json").replace("2026-12-08T10:30:00Z", expiration),
    )])
    .await;
    fake.client()
        .create_session(SessionKind::Connect, at(now))
        .await
        .unwrap()
        .expires_at
}

#[tokio::test]
async fn a_session_expires_when_its_hosted_address_stops_working_if_that_is_before_the_link_token()
{
    let now = "2026-12-08T10:00:00Z";
    let address_ends = at(now)
        .checked_add(jiff::SignedDuration::from_secs(i64::from(
            ADDRESS_LIFETIME_SECONDS,
        )))
        .unwrap();
    // Plaid reports a link token that outlives the address: the address's end is kept.
    let later = address_ends
        .checked_add(jiff::SignedDuration::from_hours(1))
        .unwrap();
    assert_eq!(expiry_of(&later.to_string(), now).await, address_ends);
}

#[tokio::test]
async fn a_session_expires_with_its_link_token_if_that_is_before_the_hosted_address() {
    let now = "2026-12-08T10:00:00Z";
    // Plaid reports a link token that ends one minute after creation: its expiration is kept.
    assert_eq!(
        expiry_of("2026-12-08T10:01:00Z", now).await,
        at("2026-12-08T10:01:00Z")
    );
}

async fn result_of(name: &str) -> SessionResult {
    result_in(fixture(name)).await
}

/// What the client reads in `answer`.
async fn result_in(answer: String) -> SessionResult {
    let fake = serve(vec![Reply::ok(answer)]).await;
    let link_token = Secret::new("link-token-placeholder-1".to_owned());
    let result = fake.client().session_result(&link_token).await.unwrap();
    let requests = fake.requests();
    assert_eq!(requests[0].path, "/link/token/get");
    assert_eq!(requests[0].body["link_token"], "link-token-placeholder-1");
    result
}

#[tokio::test]
async fn a_session_not_started_or_not_finished_is_waiting() {
    for name in [
        "link_token_get_no_session.json",
        "link_token_get_waiting.json",
    ] {
        assert!(
            matches!(result_of(name).await, SessionResult::Waiting),
            "{name}"
        );
    }
}

#[tokio::test]
async fn a_finished_connect_session_gives_its_public_token_and_its_institution() {
    for (name, token) in [
        (
            "link_token_get_connected.json",
            "public-token-placeholder-1",
        ),
        ("link_token_get_legacy.json", "public-token-placeholder-2"),
    ] {
        let result = result_of(name).await;
        let printed = format!("{result:?}");
        assert!(!printed.contains("public-token"), "{name}");
        assert!(printed.contains("\"institution-placeholder-1\""), "{name}");
        match result {
            SessionResult::Finished {
                public_token: Some(public_token),
                ..
            } => assert_eq!(public_token.expose(), token, "{name}"),
            other => panic!("{name}: {other:?}"),
        }
    }
}

#[tokio::test]
async fn a_finished_repair_session_has_no_public_token() {
    assert!(matches!(
        result_of("link_token_get_repaired.json").await,
        SessionResult::Finished {
            public_token: None,
            ..
        }
    ));
}

#[tokio::test]
async fn a_success_with_no_public_token_is_finished_with_none() {
    for (name, answer) in successes_without_a_token() {
        let result = result_in(answer).await;
        assert!(
            matches!(
                result,
                SessionResult::Finished {
                    public_token: None,
                    ..
                }
            ),
            "{name}: {result:?}"
        );
    }
}

#[tokio::test]
async fn a_success_with_no_public_token_hides_no_token_beside_it() {
    let token = "public-token-placeholder-1";
    let connected: serde_json::Value =
        serde_json::from_str(&fixture("link_token_get_connected.json")).unwrap();
    let mut answers = Vec::new();
    for (name, answer) in successes_without_a_token() {
        let mut answer: serde_json::Value = serde_json::from_str(&answer).unwrap();
        answer["link_sessions"]
            .as_array_mut()
            .unwrap()
            .push(connected["link_sessions"][0].clone());
        answers.push((name, answer.to_string()));
    }
    answers.push((
        "first of one list",
        finished_session(serde_json::json!({
            "results": {"item_add_results": [{"public_token": null}, {"public_token": token}]}
        })),
    ));
    answers.push((
        "results beside on_success",
        finished_session(serde_json::json!({
            "results": {"item_add_results": [{"public_token": null}]},
            "on_success": {"public_token": token}
        })),
    ));
    for (name, answer) in answers {
        match result_in(answer).await {
            SessionResult::Finished {
                public_token: Some(public_token),
                ..
            } => assert_eq!(public_token.expose(), token, "{name}"),
            other => panic!("{name}: {other:?}"),
        }
    }
}

#[tokio::test]
async fn a_success_wins_over_an_exit_in_the_same_session() {
    let token = "public-token-placeholder-1";
    for exit in ["exit", "on_exit"] {
        for error in [
            serde_json::Value::Null,
            serde_json::json!({"error_code": "INTERNAL_SERVER_ERROR"}),
        ] {
            for success in [
                serde_json::json!({"results": {"item_add_results": [{"public_token": token}]}}),
                serde_json::json!({"on_success": {"public_token": token}}),
                serde_json::json!({"results": {"item_add_results": [{"public_token": null}]}}),
                serde_json::json!({"on_success": {"public_token": null}}),
            ] {
                let has_token = success.to_string().contains(token);
                let mut ended = success;
                ended[exit] = serde_json::json!({"error": error});
                match result_in(finished_session(ended.clone())).await {
                    SessionResult::Finished { public_token, .. } => assert_eq!(
                        public_token.as_ref().map(Secret::expose),
                        has_token.then_some(token),
                        "{ended}"
                    ),
                    other => panic!("{ended}: {other:?}"),
                }
            }
        }
    }
}

#[tokio::test]
async fn a_success_beside_a_session_the_owner_left_counts_in_either_order() {
    let token = "public-token-placeholder-1";
    for exit in ["exit", "on_exit"] {
        for public_token in [Some(token), None] {
            let session = |ended: serde_json::Value| -> serde_json::Value {
                let answer: serde_json::Value =
                    serde_json::from_str(&finished_session(ended)).unwrap();
                answer["link_sessions"][0].clone()
            };
            let left = session(serde_json::json!({exit: {"error": null}}));
            let finished = session(serde_json::json!({
                "results": {"item_add_results": [{"public_token": public_token}]}
            }));
            for sessions in [[&left, &finished], [&finished, &left]] {
                let answer = serde_json::json!({"link_sessions": sessions}).to_string();
                match result_in(answer.clone()).await {
                    SessionResult::Finished {
                        public_token: read, ..
                    } => assert_eq!(read.as_ref().map(Secret::expose), public_token, "{answer}"),
                    other => panic!("{answer}: {other:?}"),
                }
            }
        }
    }
}

#[tokio::test]
async fn an_exit_in_the_older_field_is_read_as_one_in_the_newer() {
    let left = serde_json::json!({"error": null, "metadata": null});
    let error = serde_json::json!({"error": {"error_code": "INTERNAL_SERVER_ERROR"}});
    for ended in [
        serde_json::json!({"on_exit": left}),
        serde_json::json!({"exit": null, "on_exit": left}),
        serde_json::json!({"exit": left, "on_exit": error}),
    ] {
        let result = result_in(finished_session(ended.clone())).await;
        assert!(
            matches!(result, SessionResult::Exited),
            "{ended}: {result:?}"
        );
    }
    let result = result_in(finished_session(serde_json::json!({"on_exit": error}))).await;
    assert!(matches!(result, SessionResult::Failed { .. }), "{result:?}");
}

#[tokio::test]
async fn a_session_the_owner_left_is_exited() {
    assert!(matches!(
        result_of("link_token_get_exited.json").await,
        SessionResult::Exited
    ));
}

#[tokio::test]
async fn a_success_in_any_session_wins_over_an_exit_in_another() {
    let exited = fixture("link_token_get_exited.json");
    let connected = fixture("link_token_get_connected.json");
    let mut both: serde_json::Value = serde_json::from_str(&exited).unwrap();
    let success: serde_json::Value = serde_json::from_str(&connected).unwrap();
    both["link_sessions"]
        .as_array_mut()
        .unwrap()
        .push(success["link_sessions"][0].clone());
    let fake = serve(vec![Reply::ok(both.to_string())]).await;
    let result = fake
        .client()
        .session_result(&Secret::new("link-token-placeholder-1".to_owned()))
        .await
        .unwrap();
    assert!(
        matches!(
            result,
            SessionResult::Finished {
                public_token: Some(_),
                ..
            }
        ),
        "{result:?}"
    );
}

#[tokio::test]
async fn the_exchange_gives_the_access_token_and_the_connection() {
    let fake = serve(vec![Reply::ok(fixture("item_public_token_exchange.json"))]).await;
    let connection = fake
        .client()
        .exchange(&Secret::new("public-token-placeholder-1".to_owned()))
        .await
        .unwrap();
    assert_eq!(
        connection.access_token.expose(),
        "access-token-placeholder-1"
    );
    assert_eq!(connection.item_id, "item-placeholder-1");
    assert!(!format!("{connection:?}").contains("access-token-placeholder"));
    let requests = fake.requests();
    assert_eq!(requests[0].path, "/item/public_token/exchange");
    assert_eq!(
        requests[0].body["public_token"],
        "public-token-placeholder-1"
    );
}

#[tokio::test]
async fn the_bank_in_the_older_part_of_a_result_is_read_when_results_names_none() {
    for (older, named) in [
        ("public-token-placeholder-1", true),
        ("public-token-placeholder-9", false),
    ] {
        let mut body: serde_json::Value =
            serde_json::from_str(&fixture("link_token_get_connected.json")).unwrap();
        let session = &mut body["link_sessions"][0];
        session["results"]["item_add_results"][0]["institution"] = serde_json::Value::Null;
        session["on_success"]["public_token"] = older.into();
        let fake = serve(vec![Reply::ok(body.to_string())]).await;
        let link_token = Secret::new("link-token-placeholder-1".to_owned());
        let result = fake.client().session_result(&link_token).await.unwrap();
        let printed = format!("{result:?}");
        assert_eq!(
            printed.contains("\"institution-placeholder-1\""),
            named,
            "{older}"
        );
    }
}
