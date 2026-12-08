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
