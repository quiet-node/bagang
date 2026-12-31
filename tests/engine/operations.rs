//! Runs the first agent operations against `bagang serve`: `bagang category create` and `bagang history` with the key from `BAGANG_API_KEY`, and `POST /op/<operation>` with its version check, size limit, and refusal log (ADR-0025, ADR-0016 decisions 7 to 13).

use crate::common::{Folders, Response, Server, VERSION, create_key, http, logs, point_at, stdout};
use crate::seed;
use serde_json::Value;
use std::process::Output;

/// Runs `bagang` with `key` in `BAGANG_API_KEY`.
fn agent(folders: &Folders, key: &str, args: &[&str]) -> Output {
    folders
        .command(args)
        .env("BAGANG_API_KEY", key)
        .output()
        .unwrap()
}

fn printed(output: &Output) -> Value {
    serde_json::from_str(&stdout(output)).unwrap()
}

fn refused(output: &Output, code: &str) {
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert_eq!(printed(output)["error"]["code"], code, "{output:?}");
}

/// A running server that the tool finds, with a full, a read-only, and a sorter key.
struct Engine {
    folders: Folders,
    server: Server,
    full: String,
    read_only: String,
    sorter: String,
}

fn engine() -> Engine {
    let folders = Folders::new();
    let server = Server::start(&folders);
    point_at(&folders, &server);
    let full = create_key(&folders, "claude", "full");
    let read_only = create_key(&folders, "reader", "read-only");
    let sorter = create_key(&folders, "sorter", "sorter");
    Engine {
        folders,
        server,
        full,
        read_only,
        sorter,
    }
}

#[test]
fn a_full_key_requests_a_category_and_reads_it_back_in_history() {
    let e = engine();
    let created = agent(
        &e.folders,
        &e.full,
        &["category", "create", "Zebracafe", "--kind", "spending"],
    );
    assert!(created.status.success(), "{created:?}");
    let created = printed(&created);
    assert_eq!(created["ok"], true);
    assert_eq!(created["data"]["name"], "Zebracafe");
    assert_eq!(created["data"]["kind"], "spending");
    assert_eq!(created["data"]["state"], "waiting");
    assert_eq!(created["data"]["preview"], false);
    assert!(created["data"]["batch"].is_u64(), "{created}");
    let id = created["data"]["id"].clone();

    let history = agent(&e.folders, &e.read_only, &["history", "--agent", "claude"]);
    assert!(history.status.success(), "{history:?}");
    let history = printed(&history);
    assert_eq!(history["data"]["total"], 1);
    let entry = &history["data"]["entries"][0];
    assert_eq!(entry["actor"], "agent");
    assert_eq!(entry["agent"], "claude");
    assert_eq!(entry["operation"], "edit_categories");
    assert_eq!(entry["record"]["category_request"], id);
    assert_eq!(entry["batch"], created["data"]["batch"]);
    assert_eq!(entry["new"]["name"], "Zebracafe");
    assert_eq!(entry["new"]["state"], "waiting");
}

#[test]
fn sent_twice_the_second_request_changes_nothing_and_names_the_waiting_one() {
    let e = engine();
    let args = ["category", "create", "Zebracafe", "--kind", "spending"];
    let first = printed(&agent(&e.folders, &e.full, &args));
    let second = agent(&e.folders, &e.full, &args);
    refused(&second, "category_request_waiting");
    let message = printed(&second)["error"]["message"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(
        message.contains(&format!(", {},", first["data"]["id"])),
        "{message}"
    );
    let history = printed(&agent(
        &e.folders,
        &e.full,
        &["history", "--agent", "claude"],
    ));
    assert_eq!(history["data"]["total"], 1);
}

#[test]
fn a_preview_answers_like_the_request_and_holds_and_journals_nothing() {
    let e = engine();
    let preview = agent(
        &e.folders,
        &e.full,
        &[
            "category",
            "create",
            "Zebracafe",
            "--kind",
            "income",
            "--preview",
        ],
    );
    assert!(preview.status.success(), "{preview:?}");
    let preview = printed(&preview);
    assert_eq!(preview["data"]["preview"], true);
    assert_eq!(preview["data"]["batch"], Value::Null);
    assert_eq!(preview["data"]["state"], "waiting");
    let history = printed(&agent(
        &e.folders,
        &e.full,
        &["history", "--agent", "claude"],
    ));
    assert_eq!(history["data"]["total"], 0);
    let saved = agent(
        &e.folders,
        &e.full,
        &["category", "create", "Zebracafe", "--kind", "income"],
    );
    assert!(saved.status.success(), "{saved:?}");
}

#[test]
fn each_key_kind_runs_only_what_its_row_allows() {
    let e = engine();
    let create = ["category", "create", "Zebracafe", "--kind", "spending"];
    refused(&agent(&e.folders, &e.read_only, &create), "not_allowed");
    refused(&agent(&e.folders, &e.sorter, &create), "not_allowed");
    refused(&agent(&e.folders, &e.sorter, &["history"]), "not_allowed");
    assert!(
        agent(&e.folders, &e.read_only, &["history"])
            .status
            .success()
    );
    assert!(agent(&e.folders, &e.full, &["history"]).status.success());
    for key in [&e.read_only, &e.sorter, &e.full] {
        let listed = agent(&e.folders, key, &["category", "list"]);
        assert!(listed.status.success(), "{listed:?}");
    }
}

#[test]
fn any_key_lists_the_categories_with_their_kinds_a_page_at_a_time() {
    let e = engine();
    let listed = agent(&e.folders, &e.sorter, &["category", "list"]);
    assert!(listed.status.success(), "{listed:?}");
    let listed = printed(&listed);
    assert_eq!(listed["ok"], true);
    assert_eq!(listed["data"]["total"], 22);
    assert_eq!(listed["data"]["cursor"], Value::Null);
    let first = &listed["data"]["categories"][0];
    assert_eq!(first["id"], 1);
    assert_eq!(first["name"], "Groceries");
    assert_eq!(first["kind"], "spending");
    let from = agent(
        &e.folders,
        &e.sorter,
        &["category", "list", "--cursor", "22"],
    );
    let from = printed(&from);
    assert_eq!(from["data"]["categories"].as_array().unwrap().len(), 1);
    assert_eq!(from["data"]["total"], 22);
}

#[test]
fn a_request_to_create_a_category_whose_name_exists_is_refused_ignoring_case() {
    let e = engine();
    let create = ["category", "create", "gROCERIES", "--kind", "spending"];
    refused(&agent(&e.folders, &e.full, &create), "category_name_taken");
    let history = printed(&agent(&e.folders, &e.full, &["history"]));
    assert_eq!(history["data"]["total"], 3, "only the three keys' creation");
}

#[test]
fn without_a_key_the_engine_refuses_and_the_tool_never_uses_the_owner_socket() {
    let e = engine();
    let output = e.folders.run(&["history"]);
    refused(&output, "key_missing");
    let output = e
        .folders
        .run(&["category", "create", "Zebracafe", "--kind", "spending"]);
    refused(&output, "key_missing");
    refused(&agent(&e.folders, "not-a-key", &["history"]), "key_unknown");
}

#[test]
fn the_tool_connects_directly_and_ignores_a_proxy() {
    let e = engine();
    let output = e
        .folders
        .command(&["history"])
        .env("BAGANG_API_KEY", &e.full)
        .env("HTTP_PROXY", "http://127.0.0.1:9")
        .env("http_proxy", "http://127.0.0.1:9")
        .env("ALL_PROXY", "http://127.0.0.1:9")
        .env_remove("NO_PROXY")
        .env_remove("no_proxy")
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
}

#[test]
fn an_agent_command_without_a_running_engine_exits_3() {
    let folders = Folders::with_port(9);
    let output = folders
        .command(&["history"])
        .env("BAGANG_API_KEY", "bagang_full_00")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(3), "{output:?}");
    assert!(stdout(&output).is_empty());
}

#[test]
fn history_takes_back_the_cursor_it_gives_and_a_bare_number_is_a_usage_error() {
    let e = engine();
    let from = agent(
        &e.folders,
        &e.read_only,
        &["history", "--cursor", r#"{"entry":2}"#],
    );
    assert!(from.status.success(), "{from:?}");
    let from = printed(&from);
    let ids: Vec<_> = from["data"]["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["id"].clone())
        .collect();
    assert_eq!(ids, [Value::from(2), Value::from(1)]);
    assert_eq!(from["data"]["total"], 3);
    let bare = agent(&e.folders, &e.read_only, &["history", "--cursor", "2"]);
    assert_eq!(bare.status.code(), Some(2), "{bare:?}");
    assert!(stdout(&bare).is_empty());
}

#[test]
fn a_category_command_with_an_unknown_kind_is_a_usage_error() {
    let folders = Folders::new();
    let output = folders.run(&["category", "create", "Rent", "--kind", "savings"]);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(stdout(&output).is_empty());
}

#[test]
fn history_lists_the_changes_of_a_time_range_on_the_command_line_and_over_http() {
    let e = engine();
    let created = agent(
        &e.folders,
        &e.full,
        &["category", "create", "Zebracafe", "--kind", "spending"],
    );
    assert!(created.status.success(), "{created:?}");
    let all = printed(&agent(&e.folders, &e.read_only, &["history"]));
    let entries = all["data"]["entries"].as_array().unwrap();
    let newest = &entries[0];
    assert_eq!(newest["operation"], "edit_categories");
    let at = newest["at"].as_str().unwrap();
    let made_at = entries.iter().filter(|entry| entry["at"] == at).count();
    let before = all["data"]["total"].as_u64().unwrap() - u64::try_from(made_at).unwrap();

    let from = printed(&agent(&e.folders, &e.read_only, &["history", "--from", at]));
    assert_eq!(from["data"]["entries"][0]["id"], newest["id"], "{from}");
    assert_eq!(from["data"]["total"], made_at, "{from}");
    let to = agent(&e.folders, &e.full, &["history", "--to", at]);
    assert!(to.status.success(), "{to:?}");
    let to = printed(&to);
    assert_eq!(to["data"]["total"], before, "{to}");
    let listed = to["data"]["entries"].as_array().unwrap();
    assert!(listed.iter().all(|entry| entry["at"] != at), "{to}");
    let range = ["history", "--from", at, "--to", at, "--agent", "claude"];
    let empty = printed(&agent(&e.folders, &e.full, &range));
    assert_eq!(empty["data"]["total"], 0, "{empty}");
    assert_eq!(empty["data"]["entries"], serde_json::json!([]));
    refused(
        &agent(&e.folders, &e.sorter, &["history", "--from", at]),
        "not_allowed",
    );

    let headers = format!(
        "Authorization: Bearer {}\r\nBagang-Version: {VERSION}\r\n",
        e.read_only
    );
    let body = format!(r#"{{"from": "{at}", "agent": "claude"}}"#);
    let answered = raw(&e.server, "/op/history", &headers, &body);
    assert_eq!(answered.status, 200, "{answered:?}");
    let answered: Value = serde_json::from_str(&answered.body).unwrap();
    assert_eq!(answered["data"]["total"], 1, "{answered}");
    assert_eq!(answered["data"]["entries"][0]["id"], newest["id"]);
    let bad = raw(
        &e.server,
        "/op/history",
        &headers,
        r#"{"from": "ZEBRA-TIME-SENTINEL"}"#,
    );
    assert_code(&bad, 400, "invalid_request");
    assert!(!bad.body.contains("ZEBRA"), "{bad:?}");
    let Engine {
        folders, server, ..
    } = e;
    assert!(server.stop().success());
    let log = logs(&folders);
    let refusals = log
        .lines()
        .filter(|line| {
            line.contains("refused")
                && line.contains("agent=reader")
                && line.contains("invalid_request")
        })
        .count();
    assert_eq!(refusals, 1, "{log}");
    assert!(
        !log.contains("ZEBRA"),
        "the log holds the refused time: {log}"
    );
}

#[test]
fn the_overview_help_says_which_banks_each_notice_names() {
    let output = Folders::new().run(&["overview", "--help"]);
    assert!(output.status.success(), "{output:?}");
    let help = stdout(&output);
    for said in [
        "While a bank is still loading its history, still_loading names its connection and warns that the totals can still be too low or too high.",
        "When a connected bank whose history is complete is not read as planned, not_updating names its connection",
        "It does the same when Plaid itself has not reached the bank in the last 48 hours, even when the syncs succeed.",
        "A bank that is still loading stays in still_loading when it is not read as planned, and its warning then says why.",
        "While a refused bank transaction is still open, refused gives the number per connection and reason",
        "A refused transaction, also a refund or a deposit, can be missing from the totals or counted with an earlier amount and date, so the totals can be too low or too high.",
        "The reason not_usd counts transactions that are not in US dollars, which no total includes, except for the earlier amount of one taken in as US dollars before, and only those posted in the period or on an unknown date, or whose earlier amount was posted in the period",
    ] {
        assert!(help.contains(said), "{said}: {help}");
    }
}

#[test]
fn the_history_help_says_from_is_included_and_to_excluded() {
    let output = Folders::new().run(&["history", "--help"]);
    assert!(output.status.success(), "{output:?}");
    let help = stdout(&output);
    for named in ["from included, to excluded", "(included)", "(excluded)"] {
        assert!(help.contains(named), "{named}: {help}");
    }
}

#[test]
fn a_history_time_that_is_not_a_utc_time_to_the_millisecond_is_a_usage_error() {
    let folders = Folders::new();
    for time in [
        "2026-03-01",
        "2026-03-01T00:00:00",
        "2026-03-01T00:00:00+07:00",
        "2026-03-01 00:00:00Z",
        "2026-03-01T00:00:00.1234Z",
    ] {
        for flag in ["--from", "--to"] {
            let output = folders.run(&["history", flag, time]);
            assert_eq!(output.status.code(), Some(2), "{flag} {time}: {output:?}");
            assert!(stdout(&output).is_empty());
        }
    }
}

/// A raw `POST` to `path` with `body`, the server's Host, and the given extra header lines.
fn raw(server: &Server, path: &str, headers: &str, body: &str) -> Response {
    http(
        &server.address,
        &format!(
            "POST {path} HTTP/1.1\r\nHost: {}\r\n{headers}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            server.address,
            body.len()
        ),
    )
}

fn assert_code(response: &Response, status: u16, code: &str) {
    assert_eq!(response.status, status, "{response:?}");
    let body: Value = serde_json::from_str(&response.body).unwrap();
    assert_eq!(body["ok"], false, "{response:?}");
    assert_eq!(body["error"]["code"], code, "{response:?}");
}

#[test]
fn an_operation_checks_the_key_then_the_tool_s_version() {
    let e = engine();
    let bearer = format!("Authorization: Bearer {}\r\n", e.full);
    assert_code(&raw(&e.server, "/op/history", "", "{}"), 401, "key_missing");
    assert_code(
        &raw(&e.server, "/op/history", &bearer, "{}"),
        400,
        "version_missing",
    );
    let other = format!("{bearer}Bagang-Version: 99.0.0\r\n");
    assert_code(
        &raw(&e.server, "/op/history", &other, "{}"),
        409,
        "version_mismatch",
    );
    let current = format!("{bearer}Bagang-Version: {VERSION}\r\n");
    let answered = raw(&e.server, "/op/history", &current, "{}");
    assert_eq!(answered.status, 200, "{answered:?}");
    assert_code(
        &raw(&e.server, "/op/history", &current, r#"{"since":1}"#),
        400,
        "invalid_request",
    );
}

#[test]
fn a_request_of_1_mib_is_read_and_one_byte_more_is_refused() {
    let e = engine();
    let headers = format!(
        "Authorization: Bearer {}\r\nBagang-Version: {VERSION}\r\n",
        e.full
    );
    let fill = |size: usize| {
        let head = "{}";
        format!("{head}{}", " ".repeat(size - head.len()))
    };
    let limit = 1024 * 1024;
    let answered = raw(&e.server, "/op/history", &headers, &fill(limit));
    assert_eq!(answered.status, 200, "{}", answered.status);
    assert_code(
        &raw(&e.server, "/op/history", &headers, &fill(limit + 1)),
        413,
        "request_too_large",
    );
}

#[test]
fn the_log_holds_reads_and_refusals_and_never_a_key_or_a_category_name() {
    let e = engine();
    let create = ["category", "create", "Zebracafe", "--kind", "spending"];
    assert!(agent(&e.folders, &e.full, &create).status.success());
    refused(
        &agent(&e.folders, &e.full, &create),
        "category_request_waiting",
    );
    refused(&agent(&e.folders, &e.read_only, &create), "not_allowed");
    let taken = ["category", "create", "gROCERIES", "--kind", "spending"];
    refused(&agent(&e.folders, &e.full, &taken), "category_name_taken");
    assert!(
        agent(&e.folders, &e.read_only, &["history"])
            .status
            .success()
    );
    assert!(
        agent(&e.folders, &e.sorter, &["category", "list"])
            .status
            .success()
    );
    let Engine {
        folders,
        server,
        full,
        read_only,
        sorter,
    } = e;
    assert!(server.stop().success());
    let log = logs(&folders);
    let lines = |words: &[&str]| {
        log.lines()
            .filter(|line| words.iter().all(|word| line.contains(word)))
            .count()
    };
    assert_eq!(
        lines(&["refused", "agent=claude", "category_request_waiting"]),
        1,
        "{log}"
    );
    assert_eq!(
        lines(&["refused", "agent=reader", "not_allowed"]),
        1,
        "{log}"
    );
    assert_eq!(
        lines(&["read", "agent=reader", "op=\"history\"", "count=4"]),
        1,
        "{log}"
    );
    assert_eq!(
        lines(&["refused", "agent=claude", "category_name_taken"]),
        1,
        "{log}"
    );
    assert_eq!(
        lines(&[
            "read",
            "agent=sorter",
            "op=\"categories_and_rules\"",
            "count=22"
        ]),
        1,
        "{log}"
    );
    for secret in [
        full.as_str(),
        read_only.as_str(),
        sorter.as_str(),
        "Zebracafe",
        "gROCERIES",
        "Groceries",
    ] {
        assert!(!log.contains(secret), "the log holds {secret}: {log}");
    }
}

#[test]
fn an_operation_sent_with_another_method_is_answered_with_the_envelope() {
    let e = engine();
    let request = format!(
        "GET /op/history HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer {}\r\nBagang-Version: {VERSION}\r\nConnection: close\r\n\r\n",
        e.server.address, e.full
    );
    assert_code(&http(&e.server.address, &request), 404, "unknown_operation");
}

#[test]
fn the_queue_classify_and_explain_commands_run_by_key_kind_and_log_no_bank_text() {
    let e = engine();
    for key in [&e.read_only, &e.sorter, &e.full] {
        let queue = agent(&e.folders, key, &["queue"]);
        assert!(queue.status.success(), "{queue:?}");
        assert_eq!(printed(&queue)["data"]["total"], 0);
    }
    let merchant = [
        "classify",
        "999",
        "--category",
        "1",
        "--merchant",
        "SENTINEL-MERCHANT",
    ];
    refused(&agent(&e.folders, &e.read_only, &merchant), "not_allowed");
    refused(
        &agent(&e.folders, &e.sorter, &merchant),
        "transaction_not_in_queue",
    );
    let transfer = ["classify", "999", "--category", "20", "--only-this"];
    refused(
        &agent(&e.folders, &e.sorter, &transfer),
        "transfer_needs_full_key",
    );
    refused(
        &agent(&e.folders, &e.full, &transfer),
        "transaction_not_in_queue",
    );
    let explain = ["category", "explain", "999"];
    refused(&agent(&e.folders, &e.sorter, &explain), "not_allowed");
    refused(
        &agent(&e.folders, &e.full, &explain),
        "transaction_not_found",
    );
    let listed = agent(&e.folders, &e.sorter, &["category", "list"]);
    assert_eq!(printed(&listed)["data"]["rules_total"], 0, "{listed:?}");

    let Engine {
        folders, server, ..
    } = e;
    assert!(server.stop().success());
    let log = logs(&folders);
    for (agent, code) in [
        ("reader", "not_allowed"),
        ("sorter", "transaction_not_in_queue"),
        ("sorter", "transfer_needs_full_key"),
        ("sorter", "not_allowed"),
    ] {
        let found = log.lines().any(|line| {
            line.contains("refused")
                && line.contains(&format!("agent={agent}"))
                && line.contains(code)
        });
        assert!(found, "{agent} {code}: {log}");
    }
    assert!(!log.contains("SENTINEL"), "the log holds bank text: {log}");
}

/// A purchase whose description the log must never hold.
const ONE_PURCHASE: seed::Row = ("2026-12-01", 1234, "SENTINEL COFFEE");

#[test]
fn a_full_key_undoes_a_classify_batch_once_and_other_batches_and_keys_are_refused() {
    let e = engine();
    let account = seed::account(&e.folders, "Checking");
    seed::import(&e.folders, &account, &[ONE_PURCHASE], &[]);
    let classified = agent(
        &e.folders,
        &e.full,
        &["classify", "1", "--category", "1", "--only-this"],
    );
    assert!(classified.status.success(), "{classified:?}");
    let batch = printed(&classified)["data"]["batch"].to_string();

    let preview = agent(&e.folders, &e.full, &["undo", &batch, "--preview"]);
    assert!(preview.status.success(), "{preview:?}");
    assert_eq!(printed(&preview)["data"]["batch"], Value::Null);
    assert_eq!(printed(&preview)["data"]["restored"], 1);
    refused(
        &agent(&e.folders, &e.read_only, &["undo", &batch]),
        "not_allowed",
    );
    refused(
        &agent(&e.folders, &e.sorter, &["undo", &batch]),
        "not_allowed",
    );
    let undone = agent(&e.folders, &e.full, &["undo", &batch]);
    assert!(undone.status.success(), "{undone:?}");
    let undone = printed(&undone);
    assert_eq!(undone["data"]["undid"].to_string(), batch);
    assert_eq!(undone["data"]["restored"], 1);
    let again = agent(&e.folders, &e.full, &["undo", &batch]);
    refused(&again, "already_undone");
    let message = printed(&again)["error"]["message"].to_string();
    assert!(
        message.contains(&format!("by batch {}", undone["data"]["batch"])),
        "{message}"
    );
    assert_eq!(
        printed(&agent(&e.folders, &e.full, &["queue"]))["data"]["total"],
        1
    );

    // Batch 1 created the first key: an owner command.
    refused(
        &agent(&e.folders, &e.full, &["undo", "1"]),
        "batch_not_undoable",
    );
    refused(
        &agent(&e.folders, &e.full, &["undo", "999"]),
        "batch_not_found",
    );
    assert_eq!(agent(&e.folders, &e.full, &["undo"]).status.code(), Some(2));

    let Engine {
        folders, server, ..
    } = e;
    assert!(server.stop().success());
    let log = logs(&folders);
    for (agent, code) in [
        ("reader", "not_allowed"),
        ("claude", "already_undone"),
        ("claude", "batch_not_undoable"),
        ("claude", "batch_not_found"),
    ] {
        let found = log.lines().any(|line| {
            line.contains("refused")
                && line.contains(&format!("agent={agent}"))
                && line.contains(code)
        });
        assert!(found, "{agent} {code}: {log}");
    }
    assert!(!log.contains("SENTINEL"), "the log holds bank text: {log}");
}

#[test]
fn an_undo_of_the_next_batch_number_is_not_found_and_changes_nothing() {
    let e = engine();
    let account = seed::account(&e.folders, "Checking");
    seed::import(&e.folders, &account, &[ONE_PURCHASE], &[]);
    let shown = || {
        [&["history"][..], &["queue"], &["category", "list"]]
            .map(|args| printed(&agent(&e.folders, &e.full, args))["data"].clone())
    };
    let before = shown();
    let next = (before[0]["entries"][0]["batch"].as_i64().unwrap() + 1).to_string();

    for args in [&["undo", &next][..], &["undo", &next, "--preview"]] {
        let answer = agent(&e.folders, &e.full, args);
        refused(&answer, "batch_not_found");
        assert_eq!(
            printed(&answer)["error"]["message"],
            format!("no batch has the identifier {next}")
        );
        assert_eq!(shown(), before);
    }
    refused(
        &e.folders.run(&["undo", &next, "--owner"]),
        "batch_not_found",
    );
    assert_eq!(shown(), before);
    assert!(e.server.stop().success());
}

#[test]
fn a_full_key_corrects_a_category_it_expects_once_and_other_keys_are_refused() {
    let e = engine();
    let account = seed::account(&e.folders, "Checking");
    seed::import(&e.folders, &account, &[ONE_PURCHASE], &[]);
    let classified = agent(
        &e.folders,
        &e.full,
        &["classify", "1", "--category", "1", "--only-this"],
    );
    assert!(classified.status.success(), "{classified:?}");
    let correction = [
        "correct",
        "--transaction",
        "1",
        "--expected",
        "1",
        "--category",
        "2",
    ];

    for _ in 0..2 {
        let preview = agent(
            &e.folders,
            &e.full,
            &[&correction[..], &["--preview"]].concat(),
        );
        assert!(preview.status.success(), "{preview:?}");
        assert_eq!(printed(&preview)["data"]["batch"], Value::Null);
        assert_eq!(printed(&preview)["data"]["to"], 2);
    }
    refused(&agent(&e.folders, &e.sorter, &correction), "not_allowed");
    let corrected = agent(&e.folders, &e.full, &correction);
    assert!(corrected.status.success(), "{corrected:?}");
    let corrected = printed(&corrected);
    assert_eq!(corrected["data"]["record"]["transaction"], 1);
    assert_eq!(corrected["data"]["from"], 1);
    let history = printed(&agent(&e.folders, &e.full, &["history"]));
    let newest = &history["data"]["entries"][0];
    assert_eq!(newest["batch"], corrected["data"]["batch"]);
    assert_eq!(newest["operation"], "correct");
    assert_eq!(newest["record"]["transaction"], 1);
    assert_eq!(newest["field"], "category");
    assert_eq!(newest["new"]["category"], 2);
    let again = agent(&e.folders, &e.full, &correction);
    refused(&again, "category_differs");
    refused(
        &agent(
            &e.folders,
            &e.full,
            &[
                "correct",
                "--rule",
                "999",
                "--expected",
                "1",
                "--category",
                "2",
            ],
        ),
        "rule_not_found",
    );
    let batch = corrected["data"]["batch"].to_string();
    let undone = agent(&e.folders, &e.full, &["undo", &batch]);
    assert!(undone.status.success(), "{undone:?}");
    assert_eq!(printed(&undone)["data"]["restored"], 1);
    for usage in [
        &["correct", "--expected", "1", "--category", "2"][..],
        &[
            "correct",
            "--transaction",
            "1",
            "--rule",
            "2",
            "--expected",
            "1",
            "--category",
            "2",
        ],
        &["correct", "--transaction", "1", "--category", "2"],
    ] {
        assert_eq!(
            agent(&e.folders, &e.full, usage).status.code(),
            Some(2),
            "{usage:?}"
        );
    }

    let Engine {
        folders, server, ..
    } = e;
    assert!(server.stop().success());
    let log = logs(&folders);
    for (agent, code) in [
        ("sorter", "not_allowed"),
        ("claude", "category_differs"),
        ("claude", "rule_not_found"),
    ] {
        let found = log.lines().any(|line| {
            line.contains("refused")
                && line.contains(&format!("agent={agent}"))
                && line.contains(code)
        });
        assert!(found, "{agent} {code}: {log}");
    }
    assert!(!log.contains("SENTINEL"), "the log holds bank text: {log}");
}

#[test]
fn classify_states_its_scope_on_the_command_line() {
    let e = engine();
    let output = agent(&e.folders, &e.full, &["classify", "1", "--category", "1"]);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    let both = [
        "classify",
        "1",
        "--category",
        "1",
        "--only-this",
        "--merchant",
        "SHOP",
    ];
    assert_eq!(agent(&e.folders, &e.full, &both).status.code(), Some(2));
}

#[test]
fn a_read_only_or_full_key_finds_transactions_and_reads_accounts_and_sync_status() {
    let e = engine();
    seed::account(&e.folders, "Credit union checking");
    for key in [&e.read_only, &e.full] {
        let found = agent(
            &e.folders,
            key,
            &[
                "find",
                "--account",
                "1",
                "--state",
                "posted",
                "--from",
                "2026-03-01",
                "--to",
                "2026-03-31",
                "--min-amount",
                "-500",
                "--max-amount",
                "1250",
                "--text",
                "deli",
                "--counted",
                "true",
            ],
        );
        assert!(found.status.success(), "{found:?}");
        let found = printed(&found);
        assert_eq!(found["data"]["total"], 0);
        assert_eq!(found["data"]["transactions"], serde_json::json!([]));
        let status = agent(&e.folders, key, &["sync-status"]);
        assert!(status.status.success(), "{status:?}");
        let status = printed(&status);
        assert_eq!(status["data"]["total"], 1);
        assert_eq!(
            status["data"]["accounts"][0]["name"],
            "Credit union checking"
        );
        assert_eq!(status["data"]["accounts"][0]["connection"], Value::Null);
        assert_eq!(status["data"]["cursor"], Value::Null);
    }
}

#[test]
fn the_owner_reads_accounts_and_sync_status_with_no_key_and_without_owner_a_key_is_needed() {
    let e = engine();
    seed::account(&e.folders, "Credit union checking");
    refused(&e.folders.run(&["sync-status"]), "key_missing");
    let owner = e.folders.run(&["sync-status", "--owner"]);
    assert!(owner.status.success(), "{owner:?}");
    let owner = printed(&owner);
    assert_eq!(owner["data"]["total"], 1);
    assert_eq!(
        owner["data"]["accounts"][0]["name"],
        "Credit union checking"
    );
    assert_eq!(owner["data"]["accounts"][0]["connection"], Value::Null);
    let agent = printed(&agent(&e.folders, &e.read_only, &["sync-status"]));
    // The backups may change between the two reads, as the daily backup runs at startup.
    for field in ["accounts", "cursor", "total"] {
        assert_eq!(
            owner["data"][field], agent["data"][field],
            "the owner reads what a read-only key reads"
        );
    }
    let with_key = e
        .folders
        .command(&["sync-status", "--owner"])
        .env("BAGANG_API_KEY", &e.sorter)
        .output()
        .unwrap();
    assert!(
        with_key.status.success(),
        "the owner command ignores an agent key: {with_key:?}"
    );
    let Engine {
        folders,
        server,
        full,
        read_only,
        sorter,
    } = e;
    assert!(server.stop().success());
    let log = logs(&folders);
    let reads: Vec<&str> = log
        .lines()
        .filter(|line| line.contains("accounts_and_sync_status") && line.contains("count=1"))
        .collect();
    let owner_reads = reads
        .iter()
        .filter(|line| line.contains("owner read") && !line.contains("agent="))
        .count();
    assert_eq!(
        owner_reads, 2,
        "each owner read is a line naming no agent: {log}"
    );
    assert_eq!(
        reads
            .iter()
            .filter(|line| line.contains("agent=reader"))
            .count(),
        1,
        "{log}"
    );
    for key in [&full, &read_only, &sorter] {
        assert!(!log.contains(key.as_str()), "{log}");
    }
}

#[test]
fn a_find_with_a_date_that_is_not_a_date_is_a_usage_error() {
    let folders = Folders::new();
    for date in ["2026-13-01", "20261201", "2026-12-01T10:00:00"] {
        let output = folders.run(&["find", "--from", date]);
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert!(stdout(&output).is_empty());
    }
}

#[test]
fn a_sorter_key_is_refused_both_and_the_log_holds_no_key_and_no_search_text() {
    let e = engine();
    let search = ["find", "--text", "ZEBRA-SEARCH-SENTINEL"];
    refused(&agent(&e.folders, &e.sorter, &search), "not_allowed");
    refused(
        &agent(&e.folders, &e.sorter, &["sync-status"]),
        "not_allowed",
    );
    let headers = format!(
        "Authorization: Bearer {}\r\nBagang-Version: {VERSION}\r\n",
        e.read_only
    );
    let bad = raw(
        &e.server,
        "/op/find_transactions",
        &headers,
        r#"{"text": "ZEBRA-SEARCH-SENTINEL", "min_amount": 12.5}"#,
    );
    assert_code(&bad, 400, "invalid_request");
    assert!(!bad.body.contains("ZEBRA"), "{bad:?}");
    assert!(agent(&e.folders, &e.read_only, &search).status.success());
    let Engine {
        folders,
        server,
        full,
        read_only,
        sorter,
    } = e;
    assert!(server.stop().success());
    let log = logs(&folders);
    let lines = |words: &[&str]| {
        log.lines()
            .filter(|line| words.iter().all(|word| line.contains(word)))
            .count()
    };
    assert_eq!(
        lines(&["refused", "agent=sorter", "not_allowed"]),
        2,
        "{log}"
    );
    assert_eq!(
        lines(&["refused", "agent=reader", "invalid_request"]),
        1,
        "{log}"
    );
    assert_eq!(
        lines(&[
            "read",
            "agent=reader",
            "op=\"find_transactions\"",
            "count=0"
        ]),
        1,
        "{log}"
    );
    for secret in [full.as_str(), read_only.as_str(), sorter.as_str(), "ZEBRA"] {
        assert!(!log.contains(secret), "the log holds {secret}: {log}");
    }
}

#[test]
fn an_overview_without_both_days_of_its_period_is_a_usage_error() {
    let folders = Folders::new();
    for args in [
        &["overview", "--from", "2026-03-01"][..],
        &["overview", "--to", "2026-03-31"],
        &["overview", "--from", "20260301", "--to", "2026-03-31"],
    ] {
        let output = folders.run(args);
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert!(stdout(&output).is_empty());
    }
}

#[test]
fn the_overview_answers_a_read_only_or_full_key_and_a_sorter_s_refusal_is_logged_with_no_key() {
    let e = engine();
    let period = ["overview", "--from", "2026-03-01", "--to", "2026-03-31"];
    for key in [&e.read_only, &e.full] {
        let output = agent(&e.folders, key, &period);
        assert!(output.status.success(), "{output:?}");
        let answer = printed(&output);
        assert_eq!(answer["ok"], true, "{answer}");
        assert_eq!(answer["data"]["spending"], serde_json::json!([]));
        assert_eq!(answer["data"]["total"], 0);
        assert_eq!(answer["data"]["income"], 0);
        for line in ["transfers", "pending", "uncategorized"] {
            assert_eq!(
                answer["data"][line],
                serde_json::json!({"total": 0, "count": 0}),
                "{line}"
            );
        }
    }
    refused(&agent(&e.folders, &e.sorter, &period), "not_allowed");
    let Engine {
        folders,
        server,
        full,
        read_only,
        sorter,
    } = e;
    assert!(server.stop().success());
    let log = logs(&folders);
    let lines = |words: &[&str]| {
        log.lines()
            .filter(|line| words.iter().all(|word| line.contains(word)))
            .count()
    };
    assert_eq!(
        lines(&["refused", "agent=sorter", "not_allowed"]),
        1,
        "{log}"
    );
    assert_eq!(
        lines(&["read", "agent=reader", "op=\"overview\"", "count=0"]),
        1,
        "{log}"
    );
    for secret in [full.as_str(), read_only.as_str(), sorter.as_str()] {
        assert!(!log.contains(secret), "the log holds {secret}: {log}");
    }
}

#[test]
fn the_overview_names_a_bank_that_is_still_loading_and_not_a_removed_one() {
    let e = engine();
    let period = ["overview", "--from", "2026-03-01", "--to", "2026-03-31"];
    let still_loading = || {
        let output = agent(&e.folders, &e.read_only, &period);
        assert!(output.status.success(), "{output:?}");
        printed(&output)["data"]["still_loading"].clone()
    };
    seed::bank(&e.folders, Some("Test Bank"), true);
    assert_eq!(still_loading(), serde_json::json!([]));
    let bank: i64 = seed::bank(&e.folders, Some("Test Bank"), false)
        .parse()
        .unwrap();
    let notice = still_loading();
    assert_eq!(notice.as_array().map(Vec::len), Some(1), "{notice}");
    assert_eq!(notice[0]["connection"], bank);
    assert_eq!(notice[0]["last_sync_failed"], false);
    let warning = notice[0]["warning"].as_str().unwrap();
    // This server has no Plaid keys, so the load does not run.
    assert!(warning.contains("No Plaid keys are stored"), "{warning}");
}

#[test]
fn the_overview_and_sync_status_name_a_bank_that_is_not_read_as_no_plaid_keys_are_stored() {
    let e = engine();
    let removed = seed::bank(&e.folders, Some("SENTINEL BANK"), true);
    seed::synced(&e.folders, &removed);
    let bank = seed::bank(&e.folders, Some("SENTINEL BANK"), false);
    seed::synced(&e.folders, &bank);
    let period = ["overview", "--from", "2026-03-01", "--to", "2026-03-31"];
    let read = agent(&e.folders, &e.read_only, &period);
    assert!(read.status.success(), "{read:?}");
    assert!(!stdout(&read).contains("SENTINEL"), "{read:?}");
    let data = &printed(&read)["data"];
    assert_eq!(data["still_loading"], serde_json::json!([]));
    let named = data["not_updating"].as_array().unwrap();
    assert_eq!(named.len(), 1, "{data}");
    assert_eq!(named[0]["connection"].to_string(), bank);
    let warning = named[0]["warning"].as_str().unwrap();
    for words in ["No Plaid keys are stored", "too low", "bagang bank keys"] {
        assert!(warning.contains(words), "{words}: {warning}");
    }

    let of_agent = printed(&agent(&e.folders, &e.read_only, &["sync-status"]));
    let of_owner = printed(&e.folders.run(&["sync-status", "--owner"]));
    for status in [of_agent, of_owner] {
        let accounts = status["data"]["accounts"].as_array().unwrap();
        assert_eq!(accounts.len(), 4, "{status}");
        for account in accounts {
            let connection = &account["connection"];
            let expected = if connection["id"] == bank.parse::<i64>().unwrap() {
                Value::from(warning)
            } else {
                Value::Null
            };
            assert_eq!(connection["not_updating_warning"], expected, "{status}");
        }
    }
}

#[test]
fn the_overview_lists_the_refused_transactions_as_sync_status_does() {
    let e = engine();
    let bank = seed::bank(&e.folders, Some("Test Bank"), false);
    seed::refusal(&e.folders, &bank);
    let period = ["overview", "--from", "2026-03-01", "--to", "2026-03-31"];
    let read = agent(&e.folders, &e.read_only, &period);
    assert!(read.status.success(), "{read:?}");
    assert!(!stdout(&read).contains("SENTINEL"), "{read:?}");
    let refused = &printed(&read)["data"]["refused"];
    assert_eq!(refused.as_array().map(Vec::len), Some(1), "{refused}");
    assert_eq!(refused[0]["connection"].to_string(), bank);
    assert_eq!(refused[0]["reason"], "unknown_account");
    assert_eq!(refused[0]["count"], 1);
    let warning = refused[0]["warning"].as_str().unwrap();
    assert!(
        warning.contains("totals can be lower or higher than the bank reports"),
        "{warning}"
    );
    let status = printed(&agent(&e.folders, &e.read_only, &["sync-status"]));
    assert_eq!(&status["data"]["refused"], refused);
    let sorter = agent(&e.folders, &e.sorter, &period);
    assert!(!sorter.status.success(), "{sorter:?}");
    assert!(!stdout(&sorter).contains("unknown_account"), "{sorter:?}");
}

#[test]
fn a_sorter_s_overview_refusal_is_logged_with_no_key_and_no_bank_text_while_bank_text_is_stored() {
    let e = engine();
    let account = seed::account(&e.folders, "Checking");
    seed::import(&e.folders, &account, &[ONE_PURCHASE], &[]);
    let queue = agent(&e.folders, &e.full, &["queue"]);
    assert!(stdout(&queue).contains("SENTINEL COFFEE"), "{queue:?}");

    let period = ["overview", "--from", "2026-12-01", "--to", "2026-12-31"];
    let read = agent(&e.folders, &e.read_only, &period);
    assert!(read.status.success(), "{read:?}");
    assert_eq!(
        printed(&read)["data"]["uncategorized"],
        serde_json::json!({"total": 1234, "count": 1})
    );
    assert!(!stdout(&read).contains("SENTINEL"), "{read:?}");
    refused(&agent(&e.folders, &e.sorter, &period), "not_allowed");
    let Engine {
        folders,
        server,
        full,
        read_only,
        sorter,
    } = e;
    assert!(server.stop().success());
    let log = logs(&folders);
    let refusals: Vec<&str> = log
        .lines()
        .filter(|line| line.contains("refused"))
        .collect();
    assert_eq!(refusals.len(), 1, "{log}");
    assert!(
        refusals[0].contains("agent=sorter") && refusals[0].contains("not_allowed"),
        "{log}"
    );
    for secret in [
        full.as_str(),
        read_only.as_str(),
        sorter.as_str(),
        "SENTINEL",
    ] {
        assert!(!log.contains(secret), "the log holds {secret}: {log}");
    }
}

#[test]
fn the_owner_lists_and_answers_requests_by_command_and_the_agent_reads_their_states() {
    let e = engine();
    let created = agent(
        &e.folders,
        &e.full,
        &["category", "create", "Zebracafe", "--kind", "spending"],
    );
    let id = printed(&created)["data"]["id"].to_string();
    let other = agent(
        &e.folders,
        &e.full,
        &["category", "create", "Yakshop", "--kind", "spending"],
    );
    let other = printed(&other)["data"]["id"].to_string();

    let listed = e.folders.run(&["request", "list"]);
    assert!(listed.status.success(), "{listed:?}");
    let listed = printed(&listed);
    assert_eq!(listed["data"]["total"], 2);
    assert_eq!(listed["data"]["requests"][0]["state"], "waiting");

    let approved = e.folders.run(&["request", "approve", &id]);
    assert!(approved.status.success(), "{approved:?}");
    let approved = printed(&approved);
    assert_eq!(approved["data"]["category"]["name"], "Zebracafe");
    let declined = e.folders.run(&["request", "decline", &other]);
    assert!(declined.status.success(), "{declined:?}");
    refused(
        &e.folders.run(&["request", "approve", &id]),
        "category_request_not_waiting",
    );

    let read = agent(&e.folders, &e.full, &["category", "list"]);
    assert!(read.status.success(), "{read:?}");
    let read = printed(&read);
    assert_eq!(read["data"]["requests"][0]["state"], "approved");
    assert_eq!(read["data"]["requests"][1]["state"], "declined");
    let names: Vec<&str> = read["data"]["categories"]
        .as_array()
        .unwrap()
        .iter()
        .map(|category| category["name"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"Zebracafe"), "{read}");
    assert!(!names.contains(&"Yakshop"), "{read}");

    let history = agent(&e.folders, &e.read_only, &["history"]);
    let history = printed(&history);
    let entries = history["data"]["entries"].as_array().unwrap();
    assert_eq!(entries[0]["actor"], "owner");
    assert_eq!(entries[0]["operation"], "decline_category_request");
    let made = entries
        .iter()
        .find(|entry| entry["record"]["category"] == approved["data"]["category"]["id"])
        .unwrap();
    assert_eq!(made["actor"], "owner");
    assert_eq!(made["operation"], "approve_category_request");
    assert_eq!(made["batch"], approved["data"]["batch"]);
    assert_eq!(made["new"]["name"], "Zebracafe");
}

#[test]
fn an_agent_asks_to_rename_merge_and_change_a_kind_and_only_the_owner_s_command_applies_them() {
    let e = engine();
    let held = |args: &[&str]| {
        let output = agent(&e.folders, &e.full, args);
        assert!(output.status.success(), "{output:?}");
        let held = printed(&output);
        assert_eq!(held["data"]["state"], "waiting", "{held}");
        held["data"]["id"].to_string()
    };
    let renamed = held(&["category", "rename", "1", "Food"]);
    let merged = held(&["category", "merge", "2", "--into", "1"]);
    let kind = held(&["category", "change-kind", "16", "--kind", "transfer"]);
    let previewed = agent(
        &e.folders,
        &e.full,
        &["category", "rename", "3", "Home", "--preview"],
    );
    assert!(previewed.status.success(), "{previewed:?}");
    assert_eq!(printed(&previewed)["data"]["batch"], Value::Null);
    refused(
        &agent(
            &e.folders,
            &e.full,
            &["category", "merge", "1", "--into", "17"],
        ),
        "category_kinds_differ",
    );
    refused(
        &agent(
            &e.folders,
            &e.full,
            &["category", "rename", "1", "PAYCHECK"],
        ),
        "category_name_taken",
    );
    refused(
        &agent(&e.folders, &e.full, &["category", "rename", "1", "Food"]),
        "category_request_waiting",
    );
    refused(
        &agent(
            &e.folders,
            &e.sorter,
            &["category", "merge", "2", "--into", "1"],
        ),
        "not_allowed",
    );

    let unchanged = agent(&e.folders, &e.full, &["category", "list"]);
    let unchanged = printed(&unchanged);
    assert_eq!(unchanged["data"]["categories"][0]["name"], "Groceries");

    for id in [&renamed, &merged, &kind] {
        let approved = e.folders.run(&["request", "approve", id]);
        assert!(approved.status.success(), "{approved:?}");
    }
    let read = agent(&e.folders, &e.full, &["category", "list"]);
    assert!(read.status.success(), "{read:?}");
    let read = printed(&read);
    let categories = read["data"]["categories"].as_array().unwrap();
    assert_eq!(categories[0]["name"], "Food");
    assert!(
        !categories.iter().any(|category| category["id"] == 2),
        "{read}"
    );
    let taxes = categories
        .iter()
        .find(|category| category["id"] == 16)
        .unwrap();
    assert_eq!(taxes["kind"], "transfer");
    let states: Vec<&str> = read["data"]["requests"]
        .as_array()
        .unwrap()
        .iter()
        .map(|request| request["state"].as_str().unwrap())
        .collect();
    assert_eq!(states, ["approved", "approved", "approved"]);

    let history = agent(&e.folders, &e.read_only, &["history"]);
    let history = printed(&history);
    let entries = history["data"]["entries"].as_array().unwrap();
    let on = |category: i64, field: &str| {
        entries
            .iter()
            .find(|entry| entry["record"]["category"] == category && entry["field"] == field)
            .unwrap()
            .clone()
    };
    for (entry, old, new) in [
        (on(1, "name"), Value::from("Groceries"), Value::from("Food")),
        (
            on(2, "merged_into_category_id"),
            Value::Null,
            Value::from(1),
        ),
        (
            on(16, "kind"),
            Value::from("spending"),
            Value::from("transfer"),
        ),
    ] {
        assert_eq!(entry["actor"], "owner", "{entry}");
        assert_eq!(entry["operation"], "approve_category_request", "{entry}");
        assert_eq!((&entry["old"], &entry["new"]), (&old, &new), "{entry}");
    }
}
