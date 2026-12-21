//! Runs `bagang serve` and checks its two listeners: the HTTP port for agents, which refuses a request that does not name the server or that comes from a web page, and the owner socket, the only place the owner commands are served (ADR-0010 decisions 4 and 6, ADR-0016).

use crate::common::{Folders, RESTART, Server, VERSION, create_key, http, owner, post};

/// The Host header that names the server.
fn host(server: &Server) -> String {
    format!("Host: {}\r\n", server.address)
}

#[test]
fn the_server_binds_127_0_0_1_on_the_port_the_os_gives_for_port_0() {
    let folders = Folders::new();
    let server = Server::start(&folders);
    assert!(
        server.address.starts_with("127.0.0.1:"),
        "{}",
        server.address
    );
    assert_ne!(server.port(), 0);
    let response = http(&server.address, &post("/mcp", &host(&server)));
    assert_eq!(response.status, 401, "{response:?}");
    assert!(response.body.contains("key_missing"), "{response:?}");
}

#[test]
fn the_http_port_refuses_a_host_that_does_not_name_the_server() {
    let folders = Folders::new();
    let server = Server::start(&folders);
    let port = server.port();
    let other_port = if port == 1 { 2 } else { port - 1 };
    let refused = [
        format!("Host: localhost:{port}\r\n"),
        format!("Host: 127.0.0.1:{other_port}\r\n"),
        "Host: 127.0.0.1\r\n".to_owned(),
        format!("Host: attacker.example:{port}\r\n"),
        format!("Host: [::1]:{port}\r\n"),
        format!("Host: 0.0.0.0:{port}\r\n"),
        String::new(),
        format!("Host: {}\r\nHost: attacker.example\r\n", server.address),
    ];
    for path in ["/op/status", "/op/anything", "/mcp", "/owner/status", "/"] {
        for headers in &refused {
            let response = http(&server.address, &post(path, headers));
            assert_eq!(response.status, 403, "{path} {headers:?} {response:?}");
            assert!(
                response.body.contains(r#""code":"host_refused""#),
                "{path} {headers:?} {response:?}"
            );
            assert!(response.body.contains(r#""ok":false"#), "{response:?}");
        }
    }
}

#[test]
fn the_http_port_refuses_an_absolute_address_that_does_not_name_the_server() {
    let folders = Folders::new();
    let server = Server::start(&folders);
    let request = format!(
        "POST http://attacker.example/mcp HTTP/1.1\r\n{}Content-Length: 2\r\nConnection: close\r\n\r\n{{}}",
        host(&server)
    );
    let response = http(&server.address, &request);
    assert_eq!(response.status, 403, "{response:?}");
    assert!(response.body.contains("host_refused"), "{response:?}");
}

#[test]
fn the_http_port_refuses_any_request_that_carries_an_origin() {
    let folders = Folders::new();
    let server = Server::start(&folders);
    let origins = [
        "null".to_owned(),
        format!("http://{}", server.address),
        "http://attacker.example".to_owned(),
        String::new(),
    ];
    for path in ["/op/status", "/mcp", "/owner/status", "/"] {
        for origin in &origins {
            let headers = format!("{}Origin: {origin}\r\n", host(&server));
            let response = http(&server.address, &post(path, &headers));
            assert_eq!(response.status, 403, "{path} {origin:?} {response:?}");
            assert!(
                response.body.contains(r#""code":"origin_refused""#),
                "{path} {origin:?} {response:?}"
            );
        }
    }
}

#[test]
fn the_http_port_offers_no_owner_command() {
    let folders = Folders::new();
    let server = Server::start(&folders);
    let key = create_key(&folders, "full-agent", "full");
    let headers = format!(
        "{}Bagang-Version: {VERSION}\r\nAuthorization: Bearer {key}\r\n",
        host(&server)
    );
    for command in [
        "status",
        "create_key",
        "list_keys",
        "remove_key",
        "backup",
        "check_restore",
        "restore",
        "list_accounts",
        "create_account",
        "close_account",
        "import_ofx",
        "import_csv",
        "exclude_import",
        "mark_duplicate",
        "separate_purchases",
        "list_category_requests",
        "approve_category_request",
        "decline_category_request",
        "owner_undo",
    ] {
        for path in [format!("/owner/{command}"), format!("/op/{command}")] {
            let response = http(&server.address, &post(&path, &headers));
            assert_eq!(response.status, 404, "{path} {response:?}");
            assert!(
                response.body.contains(r#""code":"unknown_operation""#),
                "{response:?}"
            );
            assert!(!response.body.contains(VERSION), "{response:?}");
        }
    }
    // accounts_and_sync_status is also an agent operation, so only its owner path is refused here.
    let path = "/owner/accounts_and_sync_status";
    let response = http(&server.address, &post(path, &headers));
    assert_eq!(response.status, 404, "{path} {response:?}");
    assert!(
        response.body.contains(r#""code":"unknown_operation""#),
        "{response:?}"
    );
    let over_socket = owner(
        &folders.socket(),
        &post("/owner/status", &format!("Bagang-Version: {VERSION}\r\n")),
    );
    assert_eq!(over_socket.status, 200, "{over_socket:?}");
    let listed = owner(
        &folders.socket(),
        &post(
            "/owner/list_keys",
            &format!("Bagang-Version: {VERSION}\r\n"),
        ),
    );
    assert!(listed.body.contains(r#""total":1"#), "{listed:?}");
}

#[test]
fn status_over_the_owner_socket_reports_the_server_version() {
    let folders = Folders::new();
    let _server = Server::start(&folders);
    let response = owner(
        &folders.socket(),
        &post("/owner/status", &format!("Bagang-Version: {VERSION}\r\n")),
    );
    assert_eq!(response.status, 200, "{response:?}");
    let answer: serde_json::Value = serde_json::from_str(&response.body).unwrap();
    assert_eq!(answer["ok"], true, "{response:?}");
    assert_eq!(answer["data"]["version"], VERSION, "{response:?}");
}

#[test]
fn the_owner_socket_refuses_a_tool_of_another_version_and_names_both_and_the_restart() {
    let folders = Folders::new();
    let _server = Server::start(&folders);
    let response = owner(
        &folders.socket(),
        &post("/owner/status", "Bagang-Version: 9.9.9\r\n"),
    );
    assert_eq!(response.status, 409, "{response:?}");
    assert!(
        response.body.contains(r#""code":"version_mismatch""#),
        "{response:?}"
    );
    assert!(response.body.contains("9.9.9"), "{response:?}");
    assert!(response.body.contains(VERSION), "{response:?}");
    assert!(response.body.contains(RESTART), "{response:?}");

    let response = owner(&folders.socket(), &post("/owner/status", ""));
    assert_eq!(response.status, 400, "{response:?}");
    assert!(
        response.body.contains(r#""code":"version_missing""#),
        "{response:?}"
    );
    assert!(response.body.contains(VERSION), "{response:?}");
}

#[test]
fn the_owner_socket_refuses_a_body_that_is_not_the_command_s_request() {
    let folders = Folders::new();
    let _server = Server::start(&folders);
    for body in [r#"{"extra": 1}"#, "not json", ""] {
        let request = format!(
            "POST /owner/status HTTP/1.1\r\nBagang-Version: {VERSION}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let response = owner(&folders.socket(), &request);
        assert_eq!(response.status, 400, "{body:?} {response:?}");
        assert!(
            response.body.contains(r#""code":"invalid_request""#),
            "{response:?}"
        );
        assert!(!response.body.contains("extra"), "{response:?}");
    }
    let response = owner(
        &folders.socket(),
        &post("/owner/unknown", &format!("Bagang-Version: {VERSION}\r\n")),
    );
    assert_eq!(response.status, 404, "{response:?}");
    assert!(response.body.contains("unknown_operation"), "{response:?}");
}
