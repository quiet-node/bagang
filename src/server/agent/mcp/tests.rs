use super::{
    ASKED_LIMIT, Asked, OUTER_GRACE, SESSIONS_LIMIT, SessionTable, Tools, envelope, router,
    router_with, time_limit,
};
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
        bank: std::sync::Arc::default(),
        limit: Duration::from_millis(10),
        beat: Duration::from_secs(100),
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
    let app = router(
        database,
        std::sync::Arc::default(),
        Duration::from_millis(50),
    )
    .layer(axum::Extension(caller));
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
    let app = router(
        std::sync::Arc::clone(&database),
        std::sync::Arc::default(),
        limit,
    )
    .layer(axum::Extension(caller));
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

/// A new database with one full key, and that key as a caller.
async fn with_full_key() -> (
    tempfile::TempDir,
    std::path::PathBuf,
    std::sync::Arc<crate::storage::Database>,
    crate::ops::Caller,
) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(crate::storage::DATABASE_FILE);
    let crate::storage::Opened::Ready(database) = crate::storage::open(&path).unwrap() else {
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
    (dir, path, database, caller)
}

/// The request to create the spending category `name`.
fn create(name: &str) -> crate::ops::EditCategoriesRequest {
    serde_json::from_value(
        serde_json::json!({"change": "create", "name": name, "kind": "spending"}),
    )
    .unwrap()
}

/// Holds a request from `caller` to create the spending category `name`.
async fn hold(
    database: &crate::storage::Database,
    caller: &crate::ops::Caller,
    name: &str,
) -> crate::ops::HeldRequest {
    crate::ops::edit_categories(
        database,
        caller.clone(),
        create(name),
        jiff::Timestamp::now(),
    )
    .await
    .unwrap()
}

/// The tools over `database`, with no questions and no sessions.
fn tools(database: &std::sync::Arc<crate::storage::Database>) -> Tools {
    Tools {
        database: std::sync::Arc::clone(database),
        bank: std::sync::Arc::default(),
        limit: Duration::from_secs(5),
        beat: Duration::from_secs(100),
        asked: std::sync::Arc::default(),
        sessions: std::sync::Arc::default(),
    }
}

/// The state the owner's list gives the only request.
async fn only_state(database: &crate::storage::Database) -> crate::storage::RequestState {
    let listed = crate::ops::list_category_requests(
        database,
        crate::ops::Caller::Owner,
        crate::ops::ListCategoryRequests::default(),
        jiff::Timestamp::now(),
    )
    .await
    .unwrap();
    assert_eq!(listed.requests.len(), 1);
    listed.requests[0].state
}

/// A client of the 2025-11-25 revision over HTTP that declares the dialog, with one tool call left open.
struct Session {
    client: reqwest::Client,
    address: std::net::SocketAddr,
    session: String,
    call: reqwest::Response,
    pending: String,
}

impl Session {
    /// Serves `app`, opens a session, and starts an `edit_categories` call that creates "Coffee".
    async fn start(app: Router) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await });
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let initialize = serde_json::json!({
            "jsonrpc": "2.0", "id": 0, "method": "initialize",
            "params": {
                "protocolVersion": "2025-11-25",
                "capabilities": {"elicitation": {"form": {}}},
                "clientInfo": {"name": "client-2025", "version": "1.0.0"}
            }
        });
        let opened = Self::send(&client, address, None, initialize).await;
        let session = opened.headers()["mcp-session-id"]
            .to_str()
            .unwrap()
            .to_owned();
        opened.text().await.unwrap();
        let initialized =
            serde_json::json!({"jsonrpc": "2.0", "method": "notifications/initialized"});
        Self::send(&client, address, Some(&session), initialized).await;
        let call = serde_json::json!({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": {
                "name": "edit_categories",
                "arguments": {"change": "create", "name": "Coffee", "kind": "spending"}
            }
        });
        let call = Self::send(&client, address, Some(&session), call).await;
        Self {
            client,
            address,
            session,
            call,
            pending: String::new(),
        }
    }

    async fn send(
        client: &reqwest::Client,
        address: std::net::SocketAddr,
        session: Option<&str>,
        body: serde_json::Value,
    ) -> reqwest::Response {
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
        request.send().await.unwrap()
    }

    /// The next message on the open call, or `None` when none comes within `wait`.
    async fn next(&mut self, wait: Duration) -> Option<serde_json::Value> {
        tokio::time::timeout(wait, next_message(&mut self.call, &mut self.pending))
            .await
            .ok()
    }

    /// Sends `result` as the answer to the server's request `id`, and gives the HTTP status.
    async fn respond(&self, id: &serde_json::Value, result: serde_json::Value) -> u16 {
        let answer = serde_json::json!({"jsonrpc": "2.0", "id": id, "result": result});
        Self::send(&self.client, self.address, Some(&self.session), answer)
            .await
            .status()
            .as_u16()
    }

    /// Cancels the open call with `notifications/cancelled`.
    async fn cancel(&self) {
        let cancel = serde_json::json!({
            "jsonrpc": "2.0", "method": "notifications/cancelled",
            "params": {"requestId": 1, "reason": "the user stopped the call"}
        });
        let status = Self::send(&self.client, self.address, Some(&self.session), cancel)
            .await
            .status();
        assert_eq!(status.as_u16(), 202);
    }

    /// Opens the session's standalone stream, where the engine's requests go once their call is over.
    async fn standalone(&self) -> reqwest::Response {
        let stream = self
            .client
            .get(format!("http://{}/mcp", self.address))
            .header("Accept", "text/event-stream")
            .header("Mcp-Session-Id", &self.session)
            .header("MCP-Protocol-Version", "2025-11-25")
            .send()
            .await
            .unwrap();
        assert!(stream.status().is_success(), "{}", stream.status());
        stream
    }

    /// Answers every ping on `stream` until the stream ends with the session, and gives how many it answered. Fails when the session lives on past `wait`.
    async fn until_the_session_ends(&self, mut stream: reqwest::Response, wait: Duration) -> usize {
        let mut pending = String::new();
        let mut pings = 0;
        let ended = tokio::time::timeout(wait, async {
            loop {
                while let Some(end) = pending.find('\n') {
                    let line: String = pending.drain(..=end).collect();
                    if let Some(data) = line.trim_end().strip_prefix("data:")
                        && let Ok(message) = serde_json::from_str::<serde_json::Value>(data.trim())
                        && message["method"] == "ping"
                    {
                        self.respond(&message["id"], serde_json::json!({})).await;
                        pings += 1;
                    }
                }
                match stream.chunk().await {
                    Ok(Some(chunk)) => pending.push_str(std::str::from_utf8(&chunk).unwrap()),
                    Ok(None) | Err(_) => break,
                }
            }
        })
        .await;
        assert!(ended.is_ok(), "the session lives on after {pings} pings");
        pings
    }
}

#[tokio::test]
async fn a_cancelled_2025_11_25_call_ends_the_wait_and_the_request_waits_for_the_owner() {
    let (_dir, _path, database, caller) = with_full_key().await;
    let keep_alive = Duration::from_secs(1);
    let app = router_with(
        std::sync::Arc::clone(&database),
        std::sync::Arc::default(),
        Duration::from_secs(5),
        keep_alive,
    )
    .layer(axum::Extension(caller));
    let mut session = Session::start(app).await;
    let question = session.next(Duration::from_secs(10)).await.unwrap();
    assert_eq!(question["method"], "elicitation/create", "{question}");
    let standalone = session.standalone().await;
    session.cancel().await;
    // The client answers every ping it gets: the session ends idle only because the engine stopped pinging.
    session
        .until_the_session_ends(standalone, keep_alive * 30)
        .await;
    assert_eq!(
        only_state(&database).await,
        crate::storage::RequestState::Waiting
    );
}

#[tokio::test]
async fn an_answer_sent_after_the_call_was_cancelled_applies_nothing() {
    let (_dir, _path, database, caller) = with_full_key().await;
    let keep_alive = Duration::from_secs(1);
    let app = router_with(
        std::sync::Arc::clone(&database),
        std::sync::Arc::default(),
        Duration::from_secs(5),
        keep_alive,
    )
    .layer(axum::Extension(caller));
    let mut session = Session::start(app).await;
    let question = session.next(Duration::from_secs(10)).await.unwrap();
    assert_eq!(question["method"], "elicitation/create", "{question}");
    let standalone = session.standalone().await;
    session.cancel().await;
    session
        .respond(&question["id"], serde_json::json!({"action": "accept"}))
        .await;
    session
        .until_the_session_ends(standalone, keep_alive * 30)
        .await;
    assert_eq!(
        only_state(&database).await,
        crate::storage::RequestState::Waiting
    );
}

#[tokio::test]
async fn a_2025_11_25_dialog_outlives_the_session_idle_limit_while_the_client_answers_pings() {
    let (_dir, _path, database, caller) = with_full_key().await;
    let keep_alive = Duration::from_secs(1);
    let app = router_with(
        std::sync::Arc::clone(&database),
        std::sync::Arc::default(),
        Duration::from_secs(5),
        keep_alive,
    )
    .layer(axum::Extension(caller));
    let mut session = Session::start(app).await;
    let question = session.next(Duration::from_secs(10)).await.unwrap();
    assert_eq!(question["method"], "elicitation/create", "{question}");
    // Three idle limits pass while the client only answers the server's pings.
    let until = tokio::time::Instant::now() + keep_alive * 3;
    let mut pings = 0;
    while let Some(message) = session
        .next(until.saturating_duration_since(tokio::time::Instant::now()))
        .await
    {
        assert_eq!(message["method"], "ping", "{message}");
        assert_eq!(
            session.respond(&message["id"], serde_json::json!({})).await,
            202
        );
        pings += 1;
    }
    assert!(pings >= 2, "{pings} pings");
    let status = session
        .respond(&question["id"], serde_json::json!({"action": "accept"}))
        .await;
    assert_eq!(status, 202);
    // A ping the engine sent as the loop above ended can still be on the stream ahead of the call's result.
    let result = loop {
        let message = session.next(Duration::from_secs(10)).await.unwrap();
        if message["method"] != "ping" {
            break message;
        }
    };
    let envelope: serde_json::Value =
        serde_json::from_str(result["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(envelope["data"]["state"], "approved", "{envelope}");
    assert_eq!(
        only_state(&database).await,
        crate::storage::RequestState::Approved
    );
}

#[tokio::test]
async fn a_dialog_answer_after_the_client_stopped_answering_leaves_the_request_waiting() {
    let (_dir, _path, database, caller) = with_full_key().await;
    let keep_alive = Duration::from_secs(1);
    let app = router_with(
        std::sync::Arc::clone(&database),
        std::sync::Arc::default(),
        Duration::from_secs(5),
        keep_alive,
    )
    .layer(axum::Extension(caller));
    let mut session = Session::start(app).await;
    let question = session.next(Duration::from_secs(10)).await.unwrap();
    assert_eq!(question["method"], "elicitation/create", "{question}");
    // The client answers no ping: the engine stops waiting, and the request waits for the owner.
    let result = loop {
        let message = session.next(Duration::from_secs(10)).await.unwrap();
        if message["method"] != "ping" {
            break message;
        }
    };
    let envelope: serde_json::Value =
        serde_json::from_str(result["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(envelope["data"]["state"], "waiting", "{envelope}");
    tokio::time::sleep(keep_alive * 2).await;
    let status = session
        .respond(&question["id"], serde_json::json!({"action": "accept"}))
        .await;
    assert!(!(200..300).contains(&status), "{status}");
    assert_eq!(
        only_state(&database).await,
        crate::storage::RequestState::Waiting
    );
}

/// Every JSON-RPC message on `stream`, with what was read of it before in `pending`, until the stream ends or `wait` passes.
async fn every_message(
    mut stream: reqwest::Response,
    mut pending: String,
    wait: Duration,
) -> Vec<serde_json::Value> {
    let mut messages = Vec::new();
    let _ = tokio::time::timeout(wait, async {
        loop {
            while let Some(end) = pending.find('\n') {
                let line: String = pending.drain(..=end).collect();
                if let Some(data) = line.trim_end().strip_prefix("data:")
                    && let Ok(message) = serde_json::from_str::<serde_json::Value>(data.trim())
                {
                    messages.push(message);
                }
            }
            match stream.chunk().await {
                Ok(Some(chunk)) => pending.push_str(std::str::from_utf8(&chunk).unwrap()),
                Ok(None) | Err(_) => break,
            }
        }
    })
    .await;
    messages
}

/// How many of `messages` are `notifications/cancelled` for the engine's request `id`.
fn cancels_of(messages: &[serde_json::Value], id: &serde_json::Value) -> usize {
    messages
        .iter()
        .filter(|message| {
            message["method"] == "notifications/cancelled" && message["params"]["requestId"] == *id
        })
        .count()
}

#[tokio::test]
async fn a_cancelled_2025_11_25_call_cancels_the_question_with_the_client() {
    let (_dir, _path, database, caller) = with_full_key().await;
    // The first ping goes unanswered two seconds after the question, long after the client's cancel.
    let keep_alive = Duration::from_secs(3);
    let app = router_with(
        std::sync::Arc::clone(&database),
        std::sync::Arc::default(),
        Duration::from_secs(5),
        keep_alive,
    )
    .layer(axum::Extension(caller));
    let mut session = Session::start(app).await;
    let question = session.next(Duration::from_secs(10)).await.unwrap();
    assert_eq!(question["method"], "elicitation/create", "{question}");
    let standalone = session.standalone().await;
    session.cancel().await;
    // rmcp ends the call's stream on the cancel with no result, so the wait ended on the cancel and not on an unanswered ping.
    let pending = std::mem::take(&mut session.pending);
    let on_the_call = every_message(session.call, pending, keep_alive * 10).await;
    assert!(
        !on_the_call
            .iter()
            .any(|message| message["id"] == 1 && message.get("result").is_some()),
        "{on_the_call:?}"
    );
    // The engine's cancel of its question therefore comes on the standalone stream.
    let messages = every_message(standalone, String::new(), keep_alive * 10).await;
    assert_eq!(cancels_of(&messages, &question["id"]), 1, "{messages:?}");
    assert_eq!(
        only_state(&database).await,
        crate::storage::RequestState::Waiting
    );
}

#[tokio::test]
async fn an_unanswered_ping_cancels_the_question_with_the_client() {
    let (_dir, _path, database, caller) = with_full_key().await;
    let keep_alive = Duration::from_secs(1);
    let app = router_with(
        std::sync::Arc::clone(&database),
        std::sync::Arc::default(),
        Duration::from_secs(5),
        keep_alive,
    )
    .layer(axum::Extension(caller));
    let mut session = Session::start(app).await;
    let question = session.next(Duration::from_secs(10)).await.unwrap();
    assert_eq!(question["method"], "elicitation/create", "{question}");
    let standalone = session.standalone().await;
    // The client answers no ping. rmcp also cancels the ping it gave up on, so only a cancel naming the question counts.
    let pending = std::mem::take(&mut session.pending);
    let on_the_call = every_message(session.call, pending, keep_alive * 30).await;
    let result = on_the_call
        .iter()
        .find(|message| message["id"] == 1 && message.get("result").is_some())
        .unwrap_or_else(|| panic!("no result in {on_the_call:?}"));
    let envelope: serde_json::Value =
        serde_json::from_str(result["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(envelope["data"]["state"], "waiting", "{envelope}");
    let on_the_standalone = every_message(standalone, String::new(), keep_alive * 30).await;
    assert_eq!(
        cancels_of(&on_the_call, &question["id"]) + cancels_of(&on_the_standalone, &question["id"]),
        1,
        "{on_the_call:?} {on_the_standalone:?}"
    );
    assert_eq!(
        only_state(&database).await,
        crate::storage::RequestState::Waiting
    );
}

#[tokio::test]
async fn a_question_the_client_answered_with_cancel_is_never_cancelled_by_the_engine() {
    let (_dir, _path, database, caller) = with_full_key().await;
    // The first ping goes unanswered two seconds after the question, long after the client's answer.
    let keep_alive = Duration::from_secs(3);
    let app = router_with(
        std::sync::Arc::clone(&database),
        std::sync::Arc::default(),
        Duration::from_secs(5),
        keep_alive,
    )
    .layer(axum::Extension(caller));
    let mut session = Session::start(app).await;
    let question = session.next(Duration::from_secs(10)).await.unwrap();
    assert_eq!(question["method"], "elicitation/create", "{question}");
    let standalone = session.standalone().await;
    // The owner closed the dialog: the client's answer ends its request, so the engine has no request left to cancel.
    let status = session
        .respond(&question["id"], serde_json::json!({"action": "cancel"}))
        .await;
    assert_eq!(status, 202);
    let pending = std::mem::take(&mut session.pending);
    let on_the_call = every_message(session.call, pending, keep_alive * 10).await;
    let result = on_the_call
        .iter()
        .find(|message| message["id"] == 1 && message.get("result").is_some())
        .unwrap_or_else(|| panic!("no result in {on_the_call:?}"));
    let envelope: serde_json::Value =
        serde_json::from_str(result["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(envelope["data"]["state"], "waiting", "{envelope}");
    let on_the_standalone = every_message(standalone, String::new(), keep_alive * 10).await;
    assert_eq!(
        cancels_of(&on_the_call, &question["id"]) + cancels_of(&on_the_standalone, &question["id"]),
        0,
        "{on_the_call:?} {on_the_standalone:?}"
    );
    assert_eq!(
        only_state(&database).await,
        crate::storage::RequestState::Waiting
    );
}

/// The answer of a new call: `inputResponses` with `response` to the question.
fn responses(response: serde_json::Value) -> Option<rmcp::model::InputResponses> {
    Some(std::collections::BTreeMap::from([(
        super::QUESTION.to_owned(),
        response,
    )]))
}

#[tokio::test]
async fn an_accept_whose_write_failed_is_applied_when_sent_again_and_never_twice() {
    let (_dir, path, database, caller) = with_full_key().await;
    let tools = tools(&database);
    let held = hold(&database, &caller, "Coffee").await;
    let crate::ops::Caller::Agent(agent) = &caller else {
        panic!("an agent");
    };
    tools.asked.lock().unwrap().insert(
        "handle".to_owned(),
        Asked {
            key: agent.id,
            held,
            until: std::time::Instant::now() + Duration::from_secs(60),
            spent: None,
        },
    );
    let accept = || responses(serde_json::json!({"action": "accept"}));
    crate::storage::testing::fail_category_request_answers(&path);
    let failed = tools
        .answered(caller.clone(), "handle", accept(), Ok(create("Coffee")))
        .await;
    assert!(matches!(failed, Err(OpError::Internal(_))), "{failed:?}");
    crate::storage::testing::stop_failing_category_request_answers(&path);
    let applied = tools
        .answered(caller.clone(), "handle", accept(), Ok(create("Coffee")))
        .await
        .unwrap();
    assert_eq!(applied.state, crate::storage::RequestState::Approved);
    let batches = crate::storage::testing::batch_ids(&path).len();
    let again = tools
        .answered(caller.clone(), "handle", accept(), Ok(create("Coffee")))
        .await
        .unwrap();
    assert_eq!(again.state, crate::storage::RequestState::Approved);
    assert_eq!(crate::storage::testing::batch_ids(&path).len(), batches);
}

#[tokio::test]
async fn a_new_call_with_no_answer_leaves_the_handle_and_the_first_written_answer_spends_it() {
    let (_dir, path, database, caller) = with_full_key().await;
    let tools = tools(&database);
    let held = hold(&database, &caller, "Coffee").await;
    let crate::ops::Caller::Agent(agent) = &caller else {
        panic!("an agent");
    };
    tools.asked.lock().unwrap().insert(
        "handle".to_owned(),
        Asked {
            key: agent.id,
            held,
            until: std::time::Instant::now() + Duration::from_secs(60),
            spent: None,
        },
    );
    let batches = crate::storage::testing::batch_ids(&path).len();
    for no_answer in [
        None,
        responses(serde_json::json!({"action": "cancel"})),
        responses(serde_json::json!({"action": "yes"})),
    ] {
        let waiting = tools
            .answered(caller.clone(), "handle", no_answer, Ok(create("Coffee")))
            .await
            .unwrap();
        assert_eq!(waiting.state, crate::storage::RequestState::Waiting);
    }
    assert!(tools.asked.lock().unwrap()["handle"].spent.is_none());
    let applied = tools
        .answered(
            caller.clone(),
            "handle",
            responses(serde_json::json!({"action": "accept"})),
            Ok(create("Coffee")),
        )
        .await
        .unwrap();
    assert_eq!(applied.state, crate::storage::RequestState::Approved);
    let batches = batches + 1;
    assert_eq!(crate::storage::testing::batch_ids(&path).len(), batches);
    for after in [
        responses(serde_json::json!({"action": "decline"})),
        responses(serde_json::json!({"action": "accept"})),
        None,
    ] {
        let again = tools
            .answered(caller.clone(), "handle", after, Ok(create("Coffee")))
            .await
            .unwrap();
        assert_eq!(again.state, crate::storage::RequestState::Approved);
        assert_eq!(crate::storage::testing::batch_ids(&path).len(), batches);
    }
}

#[tokio::test]
async fn the_answered_handles_kept_stay_within_the_cap_after_a_burst() {
    let (_dir, _path, database, caller) = with_full_key().await;
    let tools = tools(&database);
    let crate::ops::Caller::Agent(agent) = &caller else {
        panic!("an agent");
    };
    let filler = hold(&database, &caller, "Filler").await;
    let until = std::time::Instant::now() + Duration::from_secs(60);
    {
        let mut asked = tools.asked.lock().unwrap();
        for index in 0..ASKED_LIMIT {
            let question = Asked {
                key: agent.id,
                held: filler.clone(),
                until,
                spent: Some(std::time::Instant::now()),
            };
            asked.insert(format!("filler-{index}"), question);
        }
    }
    let names = ["Coffee", "Tea", "Bakery", "Books", "Garden"];
    for name in names {
        let held = hold(&database, &caller, name).await;
        let question = Asked {
            key: agent.id,
            held,
            until,
            spent: None,
        };
        tools
            .asked
            .lock()
            .unwrap()
            .insert(name.to_owned(), question);
    }
    for name in names {
        let answered = tools
            .answered(
                caller.clone(),
                name,
                responses(serde_json::json!({"action": "decline"})),
                Ok(create(name)),
            )
            .await
            .unwrap();
        assert_eq!(answered.state, crate::storage::RequestState::Declined);
        let asked = tools.asked.lock().unwrap();
        let spent = asked
            .values()
            .filter(|question| question.spent.is_some())
            .count();
        assert!(spent <= ASKED_LIMIT, "{spent} answered handles kept");
        assert!(
            asked[name].spent.is_some(),
            "the handle just answered is kept"
        );
    }
}

#[tokio::test]
async fn only_questions_that_still_wait_count_against_the_cap() {
    let (_dir, _path, database, caller) = with_full_key().await;
    let tools = tools(&database);
    let crate::ops::Caller::Agent(agent) = &caller else {
        panic!("an agent");
    };
    let filler = hold(&database, &caller, "Filler").await;
    let until = std::time::Instant::now() + Duration::from_secs(60);
    let fill = |spent: Option<std::time::Instant>| {
        let mut asked = tools.asked.lock().unwrap();
        asked.clear();
        for index in 0..ASKED_LIMIT {
            let question = Asked {
                key: agent.id,
                held: filler.clone(),
                until,
                spent,
            };
            asked.insert(format!("filler-{index}"), question);
        }
    };
    fill(None);
    let held = hold(&database, &caller, "Coffee").await;
    let full = tools
        .ask_for_a_new_call(caller.clone(), held)
        .await
        .unwrap();
    assert!(
        matches!(full, rmcp::model::CallToolResponse::Complete(_)),
        "a full table asks no question"
    );
    fill(Some(std::time::Instant::now()));
    let held = hold(&database, &caller, "Tea").await;
    let asked = tools
        .ask_for_a_new_call(caller.clone(), held)
        .await
        .unwrap();
    assert!(
        matches!(asked, rmcp::model::CallToolResponse::InputRequired(_)),
        "answered questions do not count"
    );
    let kept = tools.asked.lock().unwrap();
    let spent = kept
        .values()
        .filter(|question| question.spent.is_some())
        .count();
    assert!(
        spent < ASKED_LIMIT,
        "the answered questions kept are bounded too"
    );
}

#[test]
fn the_session_table_forgets_ended_sessions_and_stops_at_its_cap() {
    let key = crate::storage::KeyId(1);
    let mut table = SessionTable::default();
    for index in 0..SESSIONS_LIMIT {
        let session = format!("s{index}");
        table.open(|_| true, session.clone(), key);
        assert_eq!(table.opener(&session), Some(key));
    }
    table.open(|_| true, "late".to_owned(), key);
    assert_eq!(table.opener("late"), None, "a full table keeps no more");
    assert!(table.warned);
    table.open(|_| true, "later".to_owned(), key);
    assert_eq!(table.opener("later"), None);
    table.forget(|session| session != "s0");
    assert_eq!(table.opener("s0"), None, "an ended session is forgotten");
    assert_eq!(table.opener("s1"), Some(key));
    table.open(|_| true, "late".to_owned(), key);
    assert_eq!(table.opener("late"), Some(key));
    assert!(!table.warned);
}

#[tokio::test]
async fn the_server_instructions_carry_the_bank_text_statement() {
    let (_dir, _path, database, _caller) = with_full_key().await;
    let info = rmcp::ServerHandler::get_info(&tools(&database));
    let instructions = info.instructions.unwrap_or_default();
    assert!(
        instructions.contains(bank_text_statement!()),
        "{instructions}"
    );
}

/// The tools whose answer never carries bank text (ADR-0008 decision 4): History shows `[bank text]` in its place.
const NO_BANK_TEXT: [&str; 7] = [
    "accounts_and_sync_status",
    "classify",
    "correct",
    "edit_categories",
    "history",
    "overview",
    "undo",
];

#[test]
fn every_tool_that_can_answer_with_bank_text_carries_the_statement() {
    let mut carrying = Vec::new();
    for tool in Tools::tool_router().list_all() {
        if NO_BANK_TEXT.contains(&tool.name.as_ref()) {
            continue;
        }
        let description = tool.description.unwrap_or_default();
        assert!(
            description.contains(bank_text_statement!()),
            "{}: {description}",
            tool.name
        );
        carrying.push(tool.name.into_owned());
    }
    carrying.sort();
    assert_eq!(
        carrying,
        ["categories_and_rules", "find_transactions", "work_queue"]
    );
}

#[test]
fn the_description_of_find_transactions_says_to_read_the_warnings() {
    let description = Tools::tool_router()
        .list_all()
        .into_iter()
        .find(|tool| tool.name == "find_transactions")
        .and_then(|tool| tool.description)
        .unwrap();
    assert!(
        description.contains(
            "Before you give a sum, read the warnings of the overview: purchases can be missing."
        ),
        "{description}"
    );
}

#[test]
fn the_description_of_sync_status_names_the_latest_posted_date() {
    let described = Tools::tool_router().list_all().into_iter().any(|tool| {
        tool.description.is_some_and(|description| {
            description.contains(
                "the newest posted date among its counted transactions (`latest_posted_date`, null when it has none)",
            )
        })
    });
    assert!(described);
}
