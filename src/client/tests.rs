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

fn asked(text: &str) -> Vec<super::AskedAccount> {
    serde_json::from_str(text).unwrap()
}

fn run_answers(
    questions: &[super::AskedAccount],
    answers: &str,
) -> (anyhow::Result<Vec<crate::ops::SignInAnswer>>, String) {
    let mut prompts = Vec::new();
    let result = super::ask_answers(questions, &mut answers.as_bytes(), &mut prompts);
    (result, String::from_utf8(prompts).unwrap())
}

const QUESTIONS: &str = r#"[
    {"provider_account": "account-checking-1", "name": "Checking", "institution": "Placeholder\u001b[2J Bank", "last_four": "0000",
     "matches": [{"id": 4, "name": "Old checking", "institution": "Placeholder Bank", "last_four": "0000", "closed": true}]},
    {"provider_account": "account-card-1", "name": "Credit Card", "institution": "Placeholder Bank", "last_four": null, "matches": []},
    {"provider_account": "account-savings-1", "name": "Savings", "institution": "Placeholder Bank", "last_four": "1111",
     "matches": [{"id": 5, "name": "Savings A", "institution": "Placeholder Bank", "last_four": "1111", "closed": true},
                 {"id": 6, "name": "Savings B", "institution": "Placeholder Bank", "last_four": "1111", "closed": true}]}
]"#;

#[test]
fn each_new_account_with_closed_matches_is_asked_about_and_the_others_are_not() {
    let questions = asked(QUESTIONS);
    let (answers, prompts) = run_answers(&questions, "maybe\ny\n3\nx\n2\n");
    let answers = answers.unwrap();
    let given: Vec<(&str, Option<i64>)> = answers
        .iter()
        .map(|answer| {
            (
                answer.provider_account.as_str(),
                answer.same_as.map(|id| id.0),
            )
        })
        .collect();
    assert_eq!(
        given,
        [
            ("account-checking-1", Some(4)),
            ("account-savings-1", Some(6))
        ]
    );
    assert!(
        prompts.contains("Is it the closed account Old checking (4)? Answer y or n: "),
        "{prompts}"
    );
    assert!(prompts.contains("Answer y or n."), "{prompts}");
    assert!(prompts.contains("1. Savings A (5)"), "{prompts}");
    assert!(prompts.contains("2. Savings B (6)"), "{prompts}");
    assert!(
        prompts.contains("Answer one of the numbers, or n."),
        "{prompts}"
    );
    assert!(!prompts.contains("Credit Card"), "{prompts}");
    assert!(
        !prompts.contains('\u{1b}'),
        "a name cannot change the terminal: {prompts}"
    );
}

#[test]
fn no_makes_a_new_account() {
    let questions = asked(QUESTIONS);
    let (answers, _) = run_answers(&questions, "n\nno\n");
    let answers = answers.unwrap();
    assert!(answers.iter().all(|answer| answer.same_as.is_none()));
    assert_eq!(answers.len(), 2);
}

#[test]
fn answers_that_end_early_send_nothing() {
    let questions = asked(QUESTIONS);
    let (answers, _) = run_answers(&questions, "y\n");
    let error = answers.unwrap_err().to_string();
    assert!(error.contains("nothing was stored"), "{error}");
}

#[test]
fn the_address_notice_names_the_address_and_how_to_resume_or_cancel() {
    let started = super::Started {
        id: crate::storage::SignInId(7),
        url: "https://hosted.plaid.example/link/1".to_owned(),
        expires_at: "2026-12-08T10:30:00Z".to_owned(),
    };
    let notice = super::address_notice(&started, "bagang bank connect");
    assert!(
        notice.contains("https://hosted.plaid.example/link/1"),
        "{notice}"
    );
    assert!(notice.contains("2026-12-08T10:30:00Z"), "{notice}");
    assert!(notice.contains("bagang bank connect again"), "{notice}");
    assert!(notice.contains("bagang bank cancel 7"), "{notice}");
    let notice = super::address_notice(&started, "bagang bank repair 3");
    assert!(
        notice.contains("run bagang bank repair 3 again"),
        "{notice}"
    );
}
