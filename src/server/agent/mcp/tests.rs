use super::{OUTER_GRACE, Tools, envelope, router, time_limit};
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

#[tokio::test]
async fn a_tool_past_the_limit_answers_a_timed_out_tool_result_and_its_op_runs_on() {
    let dir = tempfile::tempdir().unwrap();
    let crate::storage::Opened::Ready(database) =
        crate::storage::open(&dir.path().join(crate::storage::DATABASE_FILE)).unwrap()
    else {
        panic!("a new database is never newer");
    };
    let tools = Tools {
        database: std::sync::Arc::new(database),
        limit: Duration::from_millis(10),
        asked: std::sync::Arc::default(),
        sessions: std::sync::Arc::default(),
    };
    let caller = crate::ops::Caller::Agent(crate::ops::Agent {
        id: crate::storage::KeyId(1),
        name: "claude".to_owned(),
        kind: crate::storage::KeyKind::Full,
    });
    let (parts, ()) = axum::http::Request::builder()
        .extension(caller)
        .body(())
        .unwrap()
        .into_parts();
    let (done, finished) = tokio::sync::oneshot::channel();
    let result = tools
        .run(&parts, |_| async move {
            tokio::time::sleep(Duration::from_millis(200)).await;
            let _ = done.send(());
            Ok(())
        })
        .await
        .unwrap();
    assert_eq!(result.is_error, Some(true));
    assert_eq!(text(&result)["error"]["code"], "timed_out");
    tokio::time::timeout(Duration::from_secs(5), finished)
        .await
        .expect("the operation ran on after the answer")
        .unwrap();
}

#[tokio::test]
async fn through_the_mcp_router_a_slow_tool_answers_a_timed_out_tool_result_not_a_bare_503() {
    let dir = tempfile::tempdir().unwrap();
    let crate::storage::Opened::Ready(database) =
        crate::storage::open(&dir.path().join(crate::storage::DATABASE_FILE)).unwrap()
    else {
        panic!("a new database is never newer");
    };
    let database = std::sync::Arc::new(database);
    // A change that holds the writer makes the tool's write wait past the limit.
    let batch = crate::storage::NewBatch {
        actor: crate::storage::Actor::Owner,
        operation: crate::storage::Operation::CreateKey,
        now: jiff::Timestamp::from_millisecond(1_765_000_000_000).unwrap(),
    };
    let _held = database.write(batch, crate::storage::Mode::Save, |_| {
        std::thread::sleep(Duration::from_millis(500));
        Ok::<_, crate::storage::StorageError>(())
    });
    let caller = crate::ops::Caller::Agent(crate::ops::Agent {
        id: crate::storage::KeyId(1),
        name: "claude".to_owned(),
        kind: crate::storage::KeyKind::Full,
    });
    let app = router(database, Duration::from_millis(50)).layer(axum::Extension(caller));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await });
    let body = serde_json::json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {
            "name": "edit_categories",
            "arguments": {"change": "create", "name": "Coffee", "kind": "spending"},
            "_meta": {
                "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                "io.modelcontextprotocol/clientInfo": {"name": "c", "version": "1"},
                "io.modelcontextprotocol/clientCapabilities": {}
            }
        }
    });
    let response = reqwest::Client::builder()
        .no_proxy()
        .build()
        .unwrap()
        .post(format!("http://{address}/mcp"))
        .header("Content-Type", "application/json")
        .header("Accept", "application/json, text/event-stream")
        .header("MCP-Protocol-Version", "2026-07-28")
        .header("Mcp-Method", "tools/call")
        .header("Mcp-Name", "edit_categories")
        .body(body.to_string())
        .send()
        .await
        .unwrap();
    assert_eq!(response.status().as_u16(), 200);
    let text = response.text().await.unwrap();
    let message: serde_json::Value = serde_json::from_str(&text)
        .ok()
        .or_else(|| {
            text.lines()
                .filter_map(|line| line.strip_prefix("data:"))
                .filter_map(|data| serde_json::from_str(data.trim()).ok())
                .find(|value: &serde_json::Value| value.get("id").is_some())
        })
        .unwrap_or_else(|| panic!("no message in {text}"));
    let result = &message["result"];
    assert_eq!(result["isError"], true, "{message}");
    let envelope: serde_json::Value =
        serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(envelope["error"]["code"], "timed_out");
}

/// The next JSON-RPC message with an `id` on the event stream of `response`, read as it arrives into `pending`.
async fn next_message(response: &mut reqwest::Response, pending: &mut String) -> serde_json::Value {
    loop {
        while let Some(end) = pending.find('\n') {
            let line: String = pending.drain(..=end).collect();
            if let Some(data) = line.trim_end().strip_prefix("data:")
                && let Ok(message) = serde_json::from_str::<serde_json::Value>(data.trim())
                && message.get("id").is_some()
            {
                return message;
            }
        }
        let chunk = response.chunk().await.unwrap().expect("the stream ended");
        pending.push_str(std::str::from_utf8(&chunk).unwrap());
    }
}

#[tokio::test]
async fn the_wait_for_the_dialog_of_a_2025_11_25_client_is_not_bounded_by_the_time_limit() {
    let dir = tempfile::tempdir().unwrap();
    let crate::storage::Opened::Ready(database) =
        crate::storage::open(&dir.path().join(crate::storage::DATABASE_FILE)).unwrap()
    else {
        panic!("a new database is never newer");
    };
    let database = std::sync::Arc::new(database);
    let key = crate::ops::create_key(
        &database,
        crate::ops::Caller::Owner,
        crate::ops::CreateKeyRequest {
            name: "claude".to_owned(),
            kind: crate::storage::KeyKind::Full,
        },
        jiff::Timestamp::now(),
    )
    .await
    .unwrap();
    let caller = crate::ops::Caller::Agent(crate::ops::Agent {
        id: key.id,
        name: key.name,
        kind: crate::storage::KeyKind::Full,
    });
    // A bound far above any database step, so the test does not depend on the speed of the machine.
    let limit = Duration::from_secs(5);
    let app = router(std::sync::Arc::clone(&database), limit).layer(axum::Extension(caller));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await });
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let post = |body: serde_json::Value, session: Option<&str>| {
        let mut request = client
            .post(format!("http://{address}/mcp"))
            .header("Content-Type", "application/json")
            .header("Accept", "application/json, text/event-stream")
            .body(body.to_string());
        if let Some(session) = session {
            request = request
                .header("Mcp-Session-Id", session)
                .header("MCP-Protocol-Version", "2025-11-25");
        }
        request.send()
    };
    let initialize = serde_json::json!({
        "jsonrpc": "2.0", "id": 0, "method": "initialize",
        "params": {
            "protocolVersion": "2025-11-25",
            "capabilities": {"elicitation": {"form": {}}},
            "clientInfo": {"name": "client-2025", "version": "1.0.0"}
        }
    });
    let opened = post(initialize, None).await.unwrap();
    let session = opened.headers()["mcp-session-id"]
        .to_str()
        .unwrap()
        .to_owned();
    opened.text().await.unwrap();
    let initialized = serde_json::json!({"jsonrpc": "2.0", "method": "notifications/initialized"});
    post(initialized, Some(&session)).await.unwrap();
    let call = serde_json::json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {
            "name": "edit_categories",
            "arguments": {"change": "create", "name": "Coffee", "kind": "spending"}
        }
    });
    let mut stream = post(call, Some(&session)).await.unwrap();
    let mut pending = String::new();
    let question = next_message(&mut stream, &mut pending).await;
    assert_eq!(question["method"], "elicitation/create", "{question}");
    // Past the time limit and the outer layer's grace, the dialog still waits for the owner.
    tokio::time::sleep(limit + OUTER_GRACE + Duration::from_millis(500)).await;
    let answer =
        serde_json::json!({"jsonrpc": "2.0", "id": question["id"], "result": {"action": "accept"}});
    post(answer, Some(&session)).await.unwrap();
    let result = next_message(&mut stream, &mut pending).await;
    let envelope: serde_json::Value =
        serde_json::from_str(result["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(envelope["data"]["state"], "approved", "{envelope}");
}
