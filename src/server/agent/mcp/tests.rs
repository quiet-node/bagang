use super::{envelope, time_limit};
use crate::ops::OpError;
use axum::Router;
use axum::middleware;
use axum::routing::post;
use std::time::Duration;

fn text(result: &rmcp::model::CallToolResult) -> serde_json::Value {
    let value = serde_json::to_value(result).unwrap();
    serde_json::from_str(value["content"][0]["text"].as_str().unwrap()).unwrap()
}

#[test]
fn a_success_is_the_ok_envelope_and_an_error_is_an_error_result() {
    let ok = envelope::<u8>(Ok(7), Some("claude"));
    assert_eq!(ok.is_error, Some(false));
    assert_eq!(text(&ok), serde_json::json!({"ok": true, "data": 7}));
    let refused = envelope::<u8>(Err(OpError::NotAllowed), Some("claude"));
    assert_eq!(refused.is_error, Some(true));
    assert_eq!(text(&refused)["error"]["code"], "not_allowed");
    let failed = envelope::<u8>(Err(OpError::Internal("disk full at /var".into())), None);
    assert_eq!(failed.is_error, Some(true));
    let failed = text(&failed);
    assert_eq!(failed["error"]["code"], "internal");
    assert!(!failed.to_string().contains("disk full"));
}

#[tokio::test]
async fn a_request_rmcp_has_not_answered_within_the_limit_is_answered_timed_out() {
    let app = Router::new()
        .route(
            "/mcp",
            post(|| async {
                tokio::time::sleep(Duration::from_secs(5)).await;
                "late"
            }),
        )
        .layer(middleware::from_fn_with_state(
            Duration::from_millis(20),
            time_limit,
        ));
    let response = tower_call(app).await;
    assert_eq!(response.0, 503);
    assert!(response.1.contains("timed_out"), "{}", response.1);
}

/// Serves `app` on a free port and sends it one `POST /mcp`.
async fn tower_call(app: Router) -> (u16, String) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await });
    let response = reqwest::Client::builder()
        .no_proxy()
        .build()
        .unwrap()
        .post(format!("http://{address}/mcp"))
        .send()
        .await
        .unwrap();
    let status = response.status().as_u16();
    (status, response.text().await.unwrap())
}
