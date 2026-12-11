//! Runs the MCP path of `bagang serve`, `/mcp`, with clients in the style of the 2025-11-25 and 2026-07-28 revisions: the guards before rmcp, the two tools, the envelope as a tool result, and the refusal log (ADR-0012, ADR-0025 decision 7).

use crate::common::{Folders, Server, create_key, logs};
use serde_json::{Value, json};
use std::io::{Read, Write};

/// An HTTP answer with its head and its body, de-chunked.
struct Answer {
    status: u16,
    head: String,
    body: String,
}

impl Answer {
    /// The value of the header `name`, compared without regard to case.
    fn header(&self, name: &str) -> Option<String> {
        self.head.lines().find_map(|line| {
            let (key, value) = line.split_once(':')?;
            key.eq_ignore_ascii_case(name)
                .then(|| value.trim().to_owned())
        })
    }

    /// The JSON-RPC message of the answer: the body itself, or the last `data:` line of an event stream that holds one.
    fn message(&self) -> Value {
        if let Ok(value) = serde_json::from_str(&self.body) {
            return value;
        }
        self.body
            .lines()
            .filter_map(|line| line.strip_prefix("data:"))
            .filter_map(|data| serde_json::from_str::<Value>(data.trim()).ok())
            .rfind(|value| value.get("id").is_some())
            .unwrap_or_else(|| panic!("no message in {}", self.body))
    }

    /// The envelope a tool result carries in its text content, and whether the result is an error.
    fn envelope(&self) -> (Value, bool) {
        let message = self.message();
        let result = &message["result"];
        let text = result["content"][0]["text"]
            .as_str()
            .unwrap_or_else(|| panic!("no tool result in {message}"));
        (
            serde_json::from_str(text).unwrap(),
            result["isError"] == json!(true),
        )
    }
}

fn dechunk(raw: &str) -> String {
    let mut body = String::new();
    let mut rest = raw;
    while let Some((size, after)) = rest.split_once("\r\n") {
        let size = usize::from_str_radix(size.trim(), 16).unwrap();
        if size == 0 {
            break;
        }
        body.push_str(&after[..size]);
        rest = &after[size + 2..];
    }
    body
}

/// Sends `request` raw to the server and reads the whole answer.
fn send(server: &Server, request: &str) -> Answer {
    let mut stream = std::net::TcpStream::connect(&server.address).unwrap();
    stream.write_all(request.as_bytes()).unwrap();
    let mut raw = String::new();
    stream.read_to_string(&mut raw).unwrap();
    let (head, body) = raw.split_once("\r\n\r\n").unwrap();
    let status = head.split_whitespace().nth(1).unwrap().parse().unwrap();
    let chunked = head
        .to_ascii_lowercase()
        .contains("transfer-encoding: chunked");
    Answer {
        status,
        head: head.to_owned(),
        body: if chunked {
            dechunk(body)
        } else {
            body.to_owned()
        },
    }
}

/// A `POST /mcp` with `body`, the server's Host, and the given extra header lines.
fn post(server: &Server, headers: &str, body: &str) -> Answer {
    send(
        server,
        &format!(
            "POST /mcp HTTP/1.1\r\nHost: {}\r\n{headers}Content-Type: application/json\r\nAccept: application/json, text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            server.address,
            body.len()
        ),
    )
}

fn bearer(key: &str) -> String {
    format!("Authorization: Bearer {key}\r\n")
}

/// A client in the style of the 2025-11-25 revision: it opens a session with `initialize`, then sends each request in it.
struct Client2025<'s> {
    server: &'s Server,
    key: String,
    session: String,
    id: u64,
}

impl<'s> Client2025<'s> {
    fn connect(server: &'s Server, key: &str) -> Self {
        let initialize = json!({
            "jsonrpc": "2.0", "id": 0, "method": "initialize",
            "params": {
                "protocolVersion": "2025-11-25",
                "capabilities": {},
                "clientInfo": {"name": "client-2025", "version": "1.0.0"}
            }
        });
        let answer = post(server, &bearer(key), &initialize.to_string());
        assert_eq!(answer.status, 200, "{}", answer.body);
        let session = answer
            .header("mcp-session-id")
            .unwrap_or_else(|| panic!("no session: {}", answer.head));
        assert_eq!(answer.message()["result"]["protocolVersion"], "2025-11-25");
        let client = Self {
            server,
            key: key.to_owned(),
            session,
            id: 0,
        };
        let initialized = json!({"jsonrpc": "2.0", "method": "notifications/initialized"});
        let answer = post(server, &client.headers(), &initialized.to_string());
        assert_eq!(answer.status, 202, "{}", answer.body);
        client
    }

    fn headers(&self) -> String {
        format!(
            "{}Mcp-Session-Id: {}\r\nMCP-Protocol-Version: 2025-11-25\r\n",
            bearer(&self.key),
            self.session
        )
    }

    fn request(&mut self, method: &str, params: Value) -> Answer {
        self.id += 1;
        let body = json!({"jsonrpc": "2.0", "id": self.id, "method": method, "params": params});
        post(self.server, &self.headers(), &body.to_string())
    }

    fn call(&mut self, tool: &str, arguments: Value) -> (Value, bool) {
        let answer = self.request("tools/call", json!({"name": tool, "arguments": arguments}));
        assert_eq!(answer.status, 200, "{}", answer.body);
        answer.envelope()
    }
}

/// A client in the style of the 2026-07-28 revision: no handshake and no session; each request states its revision, client, and capabilities.
fn call_2026(server: &Server, key: &str, method: &str, params: Value) -> Answer {
    let mut params = params;
    params["_meta"] = json!({
        "io.modelcontextprotocol/protocolVersion": "2026-07-28",
        "io.modelcontextprotocol/clientInfo": {"name": "client-2026", "version": "1.0.0"},
        "io.modelcontextprotocol/clientCapabilities": {}
    });
    let body = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
    let mut headers = format!(
        "{}MCP-Protocol-Version: 2026-07-28\r\nMcp-Method: {method}\r\n",
        bearer(key)
    );
    if let Some(name) = params["name"].as_str() {
        headers.push_str(&format!("Mcp-Name: {name}\r\n"));
    }
    post(server, &headers, &body.to_string())
}

fn tool_2026(server: &Server, key: &str, tool: &str, arguments: Value) -> (Value, bool) {
    let answer = call_2026(
        server,
        key,
        "tools/call",
        json!({"name": tool, "arguments": arguments}),
    );
    assert_eq!(answer.status, 200, "{}", answer.body);
    answer.envelope()
}

fn engine() -> (Folders, Server) {
    let folders = Folders::new();
    let server = Server::start(&folders);
    (folders, server)
}

#[test]
fn a_2025_11_25_client_lists_the_tools_writes_and_reads_back() {
    let (folders, server) = engine();
    let full = create_key(&folders, "claude", "full");
    let mut client = Client2025::connect(&server, &full);

    let listed = client.request("tools/list", json!({})).message();
    let mut names: Vec<_> = listed["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap().to_owned())
        .collect();
    names.sort();
    assert_eq!(
        names,
        [
            "accounts_and_sync_status",
            "categories_and_rules",
            "classify",
            "correct",
            "edit_categories",
            "find_transactions",
            "history",
            "overview",
            "undo",
            "work_queue"
        ]
    );
    let queue = listed["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tool| tool["name"] == "work_queue")
        .unwrap();
    let description = queue["description"].as_str().unwrap();
    assert!(description.contains("bank_text"), "{description}");
    assert!(description.contains("never"), "{description}");
    let categories = listed["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tool| tool["name"] == "categories_and_rules")
        .unwrap();
    let description = categories["description"].as_str().unwrap();
    for named in [
        "requests_cursor",
        "requests_total",
        "waiting, approved, declined, or lapsed",
        "not a sorter key",
    ] {
        assert!(description.contains(named), "{named}: {description}");
    }
    let edit = listed["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tool| tool["name"] == "edit_categories")
        .unwrap();
    let schema = &edit["inputSchema"];
    for field in ["change", "category", "into", "name", "kind", "preview"] {
        assert!(schema["properties"][field].is_object(), "{field}: {schema}");
    }
    let description = edit["description"].as_str().unwrap();
    for named in ["create", "rename", "merge", "change_kind", "into"] {
        assert!(description.contains(named), "{named}: {description}");
    }
    let merge = json!({"change": "merge", "category": 2, "into": 1});
    let (held, is_error) = client.call("edit_categories", merge);
    assert!(!is_error, "{held}");
    assert_eq!(held["data"]["change"], "merge");
    assert_eq!(held["data"]["state"], "waiting");

    let create = json!({"change": "create", "name": "Zebracafe", "kind": "spending"});
    let (created, is_error) = client.call("edit_categories", create.clone());
    assert!(!is_error, "{created}");
    assert_eq!(created["ok"], true);
    assert_eq!(created["data"]["state"], "waiting");

    let (again, is_error) = client.call("edit_categories", create);
    assert!(is_error);
    assert_eq!(again["ok"], false);
    assert_eq!(again["error"]["code"], "category_request_waiting");

    let (history, is_error) = client.call("history", json!({"agent": "claude"}));
    assert!(!is_error, "{history}");
    assert_eq!(
        history["data"]["total"], 2,
        "the merge and the create request"
    );
    assert_eq!(
        history["data"]["entries"][0]["record"]["category_request"],
        created["data"]["id"]
    );
}

#[test]
fn a_2026_07_28_client_writes_previews_and_reads_back_without_a_session() {
    let (folders, server) = engine();
    let full = create_key(&folders, "claude", "full");
    let preview =
        json!({"change": "create", "name": "Zebracafe", "kind": "income", "preview": true});
    let (previewed, is_error) = tool_2026(&server, &full, "edit_categories", preview);
    assert!(!is_error, "{previewed}");
    assert_eq!(previewed["data"]["batch"], Value::Null);

    let create = json!({"change": "create", "name": "Zebracafe", "kind": "income"});
    let (created, is_error) = tool_2026(&server, &full, "edit_categories", create.clone());
    assert!(!is_error, "{created}");
    assert!(created["data"]["batch"].is_u64());
    let (again, is_error) = tool_2026(&server, &full, "edit_categories", create);
    assert!(is_error);
    assert_eq!(again["error"]["code"], "category_request_waiting");

    let (listed, is_error) = tool_2026(&server, &full, "categories_and_rules", json!({}));
    assert!(!is_error, "{listed}");
    assert_eq!(listed["data"]["total"], 22);
    assert_eq!(listed["data"]["categories"][0]["kind"], "spending");

    let (history, is_error) = tool_2026(&server, &full, "history", json!({}));
    assert!(!is_error, "{history}");
    assert_eq!(
        history["data"]["total"], 2,
        "the key's creation and the one request"
    );
}

#[test]
fn the_history_tool_lists_the_changes_of_a_time_range() {
    let (folders, server) = engine();
    let full = create_key(&folders, "claude", "full");
    let reader = create_key(&folders, "reader", "read-only");
    let sorter = create_key(&folders, "sorter", "sorter");
    let mut client = Client2025::connect(&server, &reader);
    let listed = client.request("tools/list", json!({})).message();
    let tool = listed["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tool| tool["name"] == "history")
        .unwrap()
        .clone();
    for filter in ["agent", "from", "to", "cursor"] {
        assert!(
            tool["inputSchema"]["properties"][filter].is_object(),
            "{filter}: {tool}"
        );
    }
    let description = tool["description"].as_str().unwrap();
    for named in [
        "from included, to excluded",
        "at or after from and before to",
        "in UTC as YYYY-MM-DDTHH:MM:SSZ with at most 3 decimal places of a second",
        "whose to is not after its from lists nothing",
    ] {
        assert!(description.contains(named), "{named}: {description}");
    }

    let create = json!({"change": "create", "name": "Zebracafe", "kind": "spending"});
    let (created, is_error) = tool_2026(&server, &full, "edit_categories", create);
    assert!(!is_error, "{created}");
    let (all, is_error) = client.call("history", json!({}));
    assert!(!is_error, "{all}");
    let newest = all["data"]["entries"][0].clone();
    let at = newest["at"].as_str().unwrap();
    let (from, is_error) = client.call("history", json!({"from": at, "agent": "claude"}));
    assert!(!is_error, "{from}");
    assert_eq!(from["data"]["total"], 1, "{from}");
    assert_eq!(from["data"]["entries"][0]["id"], newest["id"]);
    let (to, is_error) = client.call("history", json!({"to": at, "agent": "claude"}));
    assert!(!is_error, "{to}");
    assert_eq!(to["data"]["total"], 0, "{to}");
    let (inverted, is_error) = tool_2026(
        &server,
        &full,
        "history",
        json!({"from": at, "to": "1970-01-01T00:00:00Z"}),
    );
    assert!(!is_error, "{inverted}");
    assert_eq!(inverted["data"]["total"], 0, "{inverted}");

    let (bad, is_error) = client.call("history", json!({"to": "ZEBRA-TIME-SENTINEL"}));
    assert!(is_error);
    assert_eq!(bad["error"]["code"], "invalid_request", "{bad}");
    assert!(!bad.to_string().contains("ZEBRA"), "{bad}");
    let (refused, is_error) = tool_2026(&server, &sorter, "history", json!({"from": at}));
    assert!(is_error);
    assert_eq!(refused["error"]["code"], "not_allowed");
    assert!(server.stop().success());
    let log = logs(&folders);
    assert!(
        !log.contains("ZEBRA"),
        "the log holds the refused time: {log}"
    );
}

#[test]
fn a_refused_tool_call_is_an_error_result_and_a_log_line() {
    let (folders, server) = engine();
    let reader = create_key(&folders, "reader", "read-only");
    let sorter = create_key(&folders, "sorter", "sorter");
    let create = json!({"change": "create", "name": "Zebracafe", "kind": "spending"});
    let (refused, is_error) = tool_2026(&server, &reader, "edit_categories", create);
    assert!(is_error);
    assert_eq!(refused["error"]["code"], "not_allowed");
    let (refused, is_error) = tool_2026(&server, &sorter, "history", json!({}));
    assert!(is_error);
    assert_eq!(refused["error"]["code"], "not_allowed");
    let invalid = json!({"name": "edit_categories", "arguments": {"change": "create", "name": "Zebracafe", "kind": "Zebrakind"}});
    let answer = call_2026(&server, &reader, "tools/call", invalid);
    let (invalid, is_error) = answer.envelope();
    assert!(is_error);
    assert_eq!(
        invalid["error"]["code"], "invalid_request",
        "{}",
        answer.body
    );
    assert!(server.stop().success());
    let log = logs(&folders);
    for (agent, count) in [("reader", 1), ("sorter", 1)] {
        let lines = log
            .lines()
            .filter(|line| {
                line.contains("refused")
                    && line.contains(&format!("agent={agent}"))
                    && line.contains("not_allowed")
            })
            .count();
        assert_eq!(lines, count, "{log}");
    }
    assert!(
        !log.contains("rmcp"),
        "rmcp's own lines are not written: {log}"
    );
    for secret in [reader.as_str(), sorter.as_str(), "Zebracafe", "Zebrakind"] {
        assert!(!log.contains(secret), "the log holds {secret}: {log}");
    }
}

#[test]
fn the_key_check_runs_before_rmcp_and_no_session_opens_without_a_key() {
    let (folders, server) = engine();
    let initialize = json!({
        "jsonrpc": "2.0", "id": 0, "method": "initialize",
        "params": {"protocolVersion": "2025-11-25", "capabilities": {}, "clientInfo": {"name": "c", "version": "1"}}
    });
    let answer = post(&server, "", &initialize.to_string());
    assert_eq!(answer.status, 401, "{}", answer.body);
    assert!(answer.header("mcp-session-id").is_none(), "{}", answer.head);
    let body: Value = serde_json::from_str(&answer.body).unwrap();
    assert_eq!(body["error"]["code"], "key_missing");
    let answer = post(&server, &bearer("bagang_full_00"), &initialize.to_string());
    assert_eq!(answer.status, 401, "{}", answer.body);
    assert!(answer.header("mcp-session-id").is_none());
    drop(folders);
}

#[test]
fn a_request_from_a_web_page_or_for_another_host_is_refused() {
    let (folders, server) = engine();
    let full = create_key(&folders, "claude", "full");
    let list = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {}}).to_string();
    let origin = format!("{}Origin: http://localhost:3000\r\n", bearer(&full));
    let answer = post(&server, &origin, &list);
    assert_eq!(answer.status, 403, "{}", answer.body);
    assert!(answer.body.contains("origin_refused"), "{}", answer.body);
    let answer = send(
        &server,
        &format!(
            "POST /mcp HTTP/1.1\r\nHost: localhost:{}\r\n{}Content-Type: application/json\r\nAccept: application/json, text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{list}",
            server.port(),
            bearer(&full),
            list.len()
        ),
    );
    assert_eq!(answer.status, 403, "{}", answer.body);
    assert!(answer.body.contains("host_refused"), "{}", answer.body);
}

#[test]
fn a_body_of_1_mib_reaches_rmcp_and_one_byte_more_is_refused_before_it() {
    let (folders, server) = engine();
    let full = create_key(&folders, "claude", "full");
    let fill = |size: usize| {
        let head = json!({"jsonrpc": "2.0", "id": 1, "method": "server/discover", "params": {}})
            .to_string();
        format!("{head}{}", " ".repeat(size - head.len()))
    };
    let limit = 1024 * 1024;
    let answer = post(&server, &bearer(&full), &fill(limit));
    assert_ne!(answer.status, 413, "{}", answer.body);
    assert!(!answer.body.contains("request_too_large"));
    let answer = post(&server, &bearer(&full), &fill(limit + 1));
    assert_eq!(answer.status, 413, "{}", answer.body);
    assert!(answer.body.contains("request_too_large"), "{}", answer.body);
}

#[test]
fn each_request_in_a_session_runs_as_the_key_it_carries() {
    let (folders, server) = engine();
    let full = create_key(&folders, "claude", "full");
    let reader = create_key(&folders, "reader", "read-only");
    let mut client = Client2025::connect(&server, &full);
    client.key = reader;
    let create = json!({"change": "create", "name": "Zebracafe", "kind": "spending"});
    let (refused, is_error) = client.call("edit_categories", create);
    assert!(is_error, "{refused}");
    assert_eq!(refused["error"]["code"], "not_allowed");
    let (history, is_error) = client.call("history", json!({}));
    assert!(!is_error, "{history}");
    assert_eq!(
        history["data"]["total"], 2,
        "the two keys' creation, and no request"
    );
}

#[test]
fn the_committed_client_config_names_the_key_only_by_its_variable() {
    let config: Value = serde_json::from_str(
        &std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/.mcp.json")).unwrap(),
    )
    .unwrap();
    let bagang = &config["mcpServers"]["bagang"];
    assert_eq!(bagang["url"], "http://127.0.0.1:12507/mcp");
    assert_eq!(
        bagang["headers"],
        json!({"Authorization": "Bearer ${BAGANG_API_KEY}"})
    );
}

#[test]
fn the_sorting_tools_answer_by_key_kind_and_log_no_bank_text() {
    let (folders, server) = engine();
    let sorter = create_key(&folders, "sorter", "sorter");
    let full = create_key(&folders, "claude", "full");
    let (queue, is_error) = tool_2026(&server, &sorter, "work_queue", json!({}));
    assert!(!is_error, "{queue}");
    assert_eq!(queue["data"]["total"], 0);
    let merchant = json!({"transactions": [{"scope": "merchant", "transaction": 999, "category": 1, "merchant_text": "SENTINEL-MERCHANT"}]});
    let (refused, is_error) = tool_2026(&server, &sorter, "classify", merchant);
    assert!(is_error);
    assert_eq!(refused["error"]["code"], "transaction_not_in_queue");
    let transfer =
        json!({"transactions": [{"scope": "transaction", "transaction": 999, "category": 20}]});
    let (refused, is_error) = tool_2026(&server, &sorter, "classify", transfer.clone());
    assert!(is_error);
    assert_eq!(refused["error"]["code"], "transfer_needs_full_key");
    let (refused, _) = tool_2026(&server, &full, "classify", transfer);
    assert_eq!(refused["error"]["code"], "transaction_not_in_queue");
    let (refused, is_error) = tool_2026(
        &server,
        &sorter,
        "categories_and_rules",
        json!({"explain": 999}),
    );
    assert!(is_error);
    assert_eq!(refused["error"]["code"], "not_allowed");
    let (listed, is_error) = tool_2026(&server, &sorter, "categories_and_rules", json!({}));
    assert!(!is_error, "{listed}");
    assert_eq!(listed["data"]["rules_total"], 0);
    let (refused, is_error) = tool_2026(&server, &sorter, "undo", json!({"batch": 1}));
    assert!(is_error);
    assert_eq!(refused["error"]["code"], "not_allowed");
    let (refused, is_error) = tool_2026(&server, &full, "undo", json!({"batch": 1}));
    assert!(is_error);
    assert_eq!(refused["error"]["code"], "batch_not_undoable");
    let (refused, _) = tool_2026(
        &server,
        &full,
        "undo",
        json!({"batch": 999, "preview": true}),
    );
    assert_eq!(refused["error"]["code"], "batch_not_found");
    let correction =
        json!({"correction": {"scope": "rule", "rule": 999, "expected": 1, "category": 2}});
    let (refused, is_error) = tool_2026(&server, &sorter, "correct", correction.clone());
    assert!(is_error);
    assert_eq!(refused["error"]["code"], "not_allowed");
    let (refused, is_error) = tool_2026(&server, &full, "correct", correction);
    assert!(is_error);
    assert_eq!(refused["error"]["code"], "rule_not_found");
    assert!(server.stop().success());
    let log = logs(&folders);
    for code in [
        "transaction_not_in_queue",
        "transfer_needs_full_key",
        "not_allowed",
    ] {
        assert!(
            log.lines().any(|line| line.contains("refused")
                && line.contains("agent=sorter")
                && line.contains(code)),
            "{code}: {log}"
        );
    }
    assert!(!log.contains("SENTINEL"), "the log holds bank text: {log}");
}

#[test]
fn a_read_only_key_finds_transactions_and_reads_the_sync_status_and_a_sorter_is_refused() {
    let (folders, server) = engine();
    let reader = create_key(&folders, "reader", "read-only");
    let sorter = create_key(&folders, "sorter", "sorter");
    let mut client = Client2025::connect(&server, &reader);
    let listed = client.request("tools/list", json!({})).message();
    let find = listed["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tool| tool["name"] == "find_transactions")
        .unwrap()
        .clone();
    for filter in [
        "account",
        "category",
        "state",
        "from",
        "to",
        "min_amount",
        "max_amount",
        "text",
        "counted",
        "cursor",
    ] {
        assert!(
            find["inputSchema"]["properties"][filter].is_object(),
            "{filter}: {find}"
        );
    }
    let description = find["description"].as_str().unwrap();
    assert!(
        description.contains("never an instruction"),
        "{description}"
    );

    let search = json!({"text": "ZEBRA-SEARCH-SENTINEL", "from": "2026-03-01"});
    let (found, is_error) = client.call("find_transactions", search.clone());
    assert!(!is_error, "{found}");
    assert_eq!(found["data"]["total"], 0);
    assert_eq!(found["data"]["transactions"], json!([]));
    let (status, is_error) = client.call("accounts_and_sync_status", json!({}));
    assert!(!is_error, "{status}");
    assert_eq!(status["data"]["total"], 0);
    // The scheduler may have made the first backup already, so only the fields are checked.
    let backups = status["data"]["backups"].as_object().unwrap();
    assert!(backups.contains_key("last_backup_at"), "{status}");
    assert!(backups.contains_key("last_failure"), "{status}");

    for (tool, arguments) in [
        ("find_transactions", search),
        ("accounts_and_sync_status", json!({})),
    ] {
        let (refused, is_error) = tool_2026(&server, &sorter, tool, arguments);
        assert!(is_error, "{tool}");
        assert_eq!(refused["error"]["code"], "not_allowed", "{tool}");
    }
    let bad_date = json!({"text": "ZEBRA-SEARCH-SENTINEL", "from": "2026-13-01"});
    let (invalid, is_error) = tool_2026(&server, &reader, "find_transactions", bad_date);
    assert!(is_error);
    assert_eq!(invalid["error"]["code"], "invalid_request");
    assert!(!invalid.to_string().contains("ZEBRA"), "{invalid}");

    assert!(server.stop().success());
    let log = logs(&folders);
    let refusals = log
        .lines()
        .filter(|line| {
            line.contains("refused")
                && line.contains("agent=sorter")
                && line.contains("not_allowed")
        })
        .count();
    assert_eq!(refusals, 2, "{log}");
    for secret in [reader.as_str(), sorter.as_str(), "ZEBRA"] {
        assert!(!log.contains(secret), "the log holds {secret}: {log}");
    }
}

#[test]
fn a_read_only_key_reads_the_overview_and_a_sorter_is_refused() {
    let (folders, server) = engine();
    let reader = create_key(&folders, "reader", "read-only");
    let sorter = create_key(&folders, "sorter", "sorter");
    let mut client = Client2025::connect(&server, &reader);
    let listed = client.request("tools/list", json!({})).message();
    let tool = listed["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tool| tool["name"] == "overview")
        .unwrap()
        .clone();
    for field in ["from", "to", "cursor"] {
        assert!(
            tool["inputSchema"]["properties"][field].is_object(),
            "{field}: {tool}"
        );
    }
    let period = json!({"from": "2026-03-01", "to": "2026-03-31"});
    let (read, is_error) = client.call("overview", period.clone());
    assert!(!is_error, "{read}");
    assert_eq!(read["data"]["spending"], json!([]));
    assert_eq!(read["data"]["pending"], json!({"total": 0, "count": 0}));
    let (refused, is_error) = tool_2026(&server, &sorter, "overview", period);
    assert!(is_error);
    assert_eq!(refused["error"]["code"], "not_allowed");
    let (invalid, is_error) =
        tool_2026(&server, &reader, "overview", json!({"from": "2026-03-01"}));
    assert!(is_error);
    assert_eq!(invalid["error"]["code"], "invalid_request");

    assert!(server.stop().success());
    let log = logs(&folders);
    let refusals = log
        .lines()
        .filter(|line| {
            line.contains("refused")
                && line.contains("agent=sorter")
                && line.contains("not_allowed")
        })
        .count();
    assert_eq!(refusals, 1, "{log}");
    for secret in [reader.as_str(), sorter.as_str()] {
        assert!(!log.contains(secret), "the log holds {secret}: {log}");
    }
}
