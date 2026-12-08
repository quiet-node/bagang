use super::{bearer, check};
use crate::ops::OpError;
use axum::http::{HeaderMap, HeaderValue, Uri, header};

const HOST: &str = "127.0.0.1:12508";

fn headers(pairs: &[(header::HeaderName, &str)]) -> HeaderMap {
    let mut map = HeaderMap::new();
    for (name, value) in pairs {
        map.append(name, HeaderValue::from_str(value).unwrap());
    }
    map
}

fn code(result: Result<(), OpError>) -> Option<&'static str> {
    result.err().map(|error| error.code())
}

#[test]
fn a_request_that_names_the_server_and_has_no_origin_passes() {
    let path: Uri = "/op/status".parse().unwrap();
    assert!(check(&headers(&[(header::HOST, HOST)]), &path, HOST).is_ok());
    let absolute: Uri = format!("http://{HOST}/mcp").parse().unwrap();
    assert!(check(&headers(&[(header::HOST, HOST)]), &absolute, HOST).is_ok());
}

#[test]
fn any_origin_is_refused_even_with_the_right_host() {
    let path: Uri = "/mcp".parse().unwrap();
    for origin in ["null", "http://127.0.0.1:12508", "https://example.com", ""] {
        let map = headers(&[(header::HOST, HOST), (header::ORIGIN, origin)]);
        assert_eq!(
            code(check(&map, &path, HOST)),
            Some("origin_refused"),
            "{origin:?}"
        );
    }
}

#[test]
fn a_host_that_does_not_name_the_bound_address_is_refused() {
    let path: Uri = "/mcp".parse().unwrap();
    for host in [
        "localhost:12508",
        "127.0.0.1",
        "127.0.0.1:12507",
        "127.0.0.1:12508.",
        "[::1]:12508",
        "example.com",
    ] {
        let map = headers(&[(header::HOST, host)]);
        assert_eq!(
            code(check(&map, &path, HOST)),
            Some("host_refused"),
            "{host}"
        );
    }
    assert_eq!(
        code(check(&HeaderMap::new(), &path, HOST)),
        Some("host_refused")
    );
    let twice = headers(&[(header::HOST, HOST), (header::HOST, HOST)]);
    assert_eq!(code(check(&twice, &path, HOST)), Some("host_refused"));
}

#[test]
fn an_absolute_address_that_does_not_name_the_server_is_refused() {
    let absolute: Uri = "http://example.com/mcp".parse().unwrap();
    let map = headers(&[(header::HOST, HOST)]);
    assert_eq!(code(check(&map, &absolute, HOST)), Some("host_refused"));
}

fn key(pairs: &[(header::HeaderName, &str)]) -> Option<String> {
    bearer(&headers(pairs)).map(|key| key.expose().to_owned())
}

#[test]
fn the_key_is_read_from_a_bearer_authorization_header() {
    assert_eq!(
        key(&[(header::AUTHORIZATION, "Bearer bagang_full_00")]).as_deref(),
        Some("bagang_full_00")
    );
    assert_eq!(
        key(&[(header::AUTHORIZATION, "bearer bagang_full_00")]).as_deref(),
        Some("bagang_full_00")
    );
}

#[test]
fn no_authorization_header_is_no_key() {
    assert_eq!(key(&[(header::HOST, HOST)]), None);
}

#[test]
fn an_authorization_header_that_is_not_one_bearer_key_gives_an_empty_key() {
    for value in ["Basic YWdlbnQ6a2V5", "Bearer", "bagang_full_00", ""] {
        assert_eq!(
            key(&[(header::AUTHORIZATION, value)]).as_deref(),
            Some(""),
            "{value:?}"
        );
    }
    let twice = key(&[
        (header::AUTHORIZATION, "Bearer bagang_full_00"),
        (header::AUTHORIZATION, "Bearer bagang_full_00"),
    ]);
    assert_eq!(twice.as_deref(), Some(""));
    let mut map = HeaderMap::new();
    map.insert(
        header::AUTHORIZATION,
        HeaderValue::from_bytes(b"Bearer \xff").unwrap(),
    );
    assert_eq!(
        bearer(&map).map(|key| key.expose().to_owned()).as_deref(),
        Some("")
    );
}

#[tokio::test]
async fn an_operation_within_its_limit_answers_with_its_own_result() {
    let answered = super::within(std::time::Duration::from_secs(5), async { Ok(7) }).await;
    assert_eq!(answered.unwrap(), 7);
    let refused = super::within::<()>(std::time::Duration::from_secs(5), async {
        Err(OpError::NotAllowed)
    })
    .await;
    assert_eq!(code(refused), Some("not_allowed"));
}

#[tokio::test]
async fn an_operation_past_its_limit_is_answered_timed_out_and_still_runs_to_completion() {
    let (done, finished) = tokio::sync::oneshot::channel();
    let answered = super::within::<()>(std::time::Duration::from_millis(10), async move {
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        let _ = done.send(());
        Ok(())
    })
    .await;
    assert_eq!(code(answered), Some("timed_out"));
    tokio::time::timeout(std::time::Duration::from_secs(5), finished)
        .await
        .expect("the operation ran on after the answer")
        .unwrap();
}

#[test]
fn the_engine_handles_an_agent_request_for_30_seconds() {
    assert_eq!(
        crate::server::TIME_LIMIT,
        std::time::Duration::from_secs(30)
    );
    assert_eq!(super::REQUEST_LIMIT, 1_048_576);
}
