use super::ask_keys;
use crate::plaid::Environment;

/// Runs the prompt on `answers` and returns its result and everything it wrote.
fn ask(answers: &str) -> (anyhow::Result<crate::ops::SetPlaidKeysRequest>, String) {
    let mut prompts = Vec::new();
    let result = ask_keys(&mut answers.as_bytes(), &mut prompts, false);
    (result, String::from_utf8(prompts).unwrap())
}

#[test]
fn the_prompt_reads_the_environment_and_the_two_keys_and_never_writes_a_key() {
    let (request, prompts) = ask("production\nsentinel-client-id\nsentinel-plaid-secret\n");
    let request = request.unwrap();
    assert_eq!(request.environment, Environment::Production);
    assert_eq!(request.client_id.expose(), "sentinel-client-id");
    assert_eq!(request.secret.expose(), "sentinel-plaid-secret");
    assert!(
        prompts.contains("Environment, sandbox or production"),
        "{prompts}"
    );
    assert!(prompts.contains("client_id: "), "{prompts}");
    assert!(prompts.contains("secret: "), "{prompts}");
    assert!(!prompts.contains("sentinel"), "{prompts}");
}

#[test]
fn an_environment_that_is_neither_is_asked_again() {
    let (request, prompts) =
        ask("development\n Sandbox \nsentinel-client-id\nsentinel-plaid-secret\n");
    assert_eq!(request.unwrap().environment, Environment::Sandbox);
    assert!(
        prompts.contains("Answer sandbox or production."),
        "{prompts}"
    );
}

#[test]
fn an_empty_key_or_an_input_that_ends_early_stores_nothing() {
    for answers in [
        "sandbox\n\nsentinel-plaid-secret\n",
        "sandbox\nsentinel-client-id\n",
        "",
    ] {
        let (request, _) = ask(answers);
        let error = request.unwrap_err().to_string();
        assert!(error.contains("nothing was stored"), "{error}");
        assert!(!error.contains("sentinel"), "{error}");
    }
}
