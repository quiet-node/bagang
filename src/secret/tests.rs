use super::Secret;

#[test]
fn a_secret_formats_as_redacted() {
    let secret = Secret::new("bagang_full_00ff".to_owned());
    assert_eq!(format!("{secret}"), "[redacted]");
    assert_eq!(format!("{secret:?}"), "[redacted]");
    assert_eq!(format!("{:?}", Some(&secret)), "Some([redacted])");
}

#[test]
fn expose_gives_the_text() {
    assert_eq!(
        Secret::new("bagang_full_00ff".to_owned()).expose(),
        "bagang_full_00ff"
    );
}

#[test]
fn a_secret_is_read_from_a_json_string_and_sent_only_where_a_field_names_it() {
    let secret: Secret = serde_json::from_str(r#""bagang_full_00ff""#).unwrap();
    assert_eq!(secret.expose(), "bagang_full_00ff");
    assert!(serde_json::from_str::<Secret>("12").is_err());
    #[derive(serde::Serialize)]
    struct Request {
        #[serde(serialize_with = "super::send")]
        key: Secret,
    }
    let sent = serde_json::to_string(&Request { key: secret }).unwrap();
    assert_eq!(sent, r#"{"key":"bagang_full_00ff"}"#);
}
