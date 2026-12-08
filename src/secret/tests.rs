use super::Secret;

#[test]
fn formatting_never_prints_the_value() {
    let token = Secret::new(String::from("sentinel-value"));
    assert_eq!(format!("{token}"), "[redacted]");
    assert_eq!(format!("{token:?}"), "[redacted]");
    assert_eq!(format!("{:?}", Some(&token)), "Some([redacted])");
    assert_eq!(token.expose(), "sentinel-value");
}

#[test]
fn reads_from_a_json_string() {
    let token: Secret = serde_json::from_str("\"sentinel-value\"").unwrap();
    assert_eq!(token.expose(), "sentinel-value");
}
