use super::{
    CreateKeyRequest, CreatedKey, KeyEntry, ListKeysRequest, RemoveKeyRequest, RemovedKey,
    authenticate, create_key, list_keys, remove_key,
};
use crate::ops::{Agent, Caller, OpError};
use crate::secret::Secret;
use crate::storage::testing::{StoredBatch, batches, entry_values, key_hashes};
use crate::storage::{self, DATABASE_FILE, Database, KeyId, KeyKind, Opened};
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use tempfile::TempDir;

struct Fixture {
    database: Database,
    path: PathBuf,
    _dir: TempDir,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(DATABASE_FILE);
    let Opened::Ready(database) = storage::open(&path).unwrap() else {
        panic!("a new database is never newer");
    };
    Fixture {
        database,
        path,
        _dir: dir,
    }
}

fn now() -> jiff::Timestamp {
    jiff::Timestamp::from_millisecond(1_765_000_000_000).unwrap()
}

async fn create(fixture: &Fixture, name: &str, kind: KeyKind) -> Result<CreatedKey, OpError> {
    create_key(
        &fixture.database,
        Caller::Owner,
        CreateKeyRequest {
            name: name.to_owned(),
            kind,
        },
        now(),
    )
    .await
}

async fn remove(fixture: &Fixture, id: KeyId) -> Result<RemovedKey, OpError> {
    remove_key(
        &fixture.database,
        Caller::Owner,
        RemoveKeyRequest { id },
        now(),
    )
    .await
}

async fn list(fixture: &Fixture, cursor: Option<KeyId>) -> super::KeyList {
    list_keys(&fixture.database, Caller::Owner, ListKeysRequest { cursor })
        .await
        .unwrap()
}

async fn check(fixture: &Fixture, key: &str) -> Result<Agent, OpError> {
    authenticate(&fixture.database, Some(Secret::new(key.to_owned()))).await
}

fn owner_batch(operation: &str) -> StoredBatch {
    StoredBatch {
        actor: "owner".to_owned(),
        operation: operation.to_owned(),
    }
}

#[tokio::test]
async fn a_key_is_its_kind_s_prefix_and_32_random_bytes_in_lowercase_hex() {
    let fixture = fixture();
    let kinds = [
        (KeyKind::ReadOnly, "bagang_readonly_"),
        (KeyKind::Sorter, "bagang_sorter_"),
        (KeyKind::Full, "bagang_full_"),
    ];
    let mut seen = Vec::new();
    for (index, (kind, prefix)) in kinds.into_iter().enumerate() {
        let created = create(&fixture, &format!("agent-{index}"), kind)
            .await
            .unwrap();
        assert_eq!(created.kind, kind);
        let text = created.key.expose();
        let hex = text.strip_prefix(prefix).unwrap();
        assert_eq!(hex.len(), 64, "{text}");
        assert!(
            hex.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
            "{text}"
        );
        seen.push(hex.to_owned());
    }
    seen.sort();
    seen.dedup();
    assert_eq!(seen.len(), 3, "each key has its own random bytes");
}

#[tokio::test]
async fn the_engine_stores_only_the_sha_256_hash_of_a_key() {
    let fixture = fixture();
    let created = create(&fixture, "claude", KeyKind::Full).await.unwrap();
    let key = created.key.expose().to_owned();
    let expected: [u8; 32] = Sha256::digest(key.as_bytes()).into();
    assert_eq!(key_hashes(&fixture.path), [expected.to_vec()]);
    drop(fixture.database);
    let mut stored = Vec::new();
    for entry in std::fs::read_dir(fixture.path.parent().unwrap()).unwrap() {
        stored.extend(std::fs::read(entry.unwrap().path()).unwrap());
    }
    let hex = key.strip_prefix("bagang_full_").unwrap();
    let raw: Vec<u8> = (0..32)
        .map(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).unwrap())
        .collect();
    for needle in [key.as_bytes(), hex.as_bytes(), raw.as_slice()] {
        assert!(
            !stored.windows(needle.len()).any(|window| window == needle),
            "the database files hold the key"
        );
    }
}

#[tokio::test]
async fn creating_a_key_is_one_owner_batch_whose_entry_holds_no_key_and_no_hash() {
    let fixture = fixture();
    let created = create(&fixture, "claude", KeyKind::Sorter).await.unwrap();
    assert_eq!(batches(&fixture.path), [owner_batch("create_key")]);
    let entries = entry_values(&fixture.path);
    assert_eq!(entries.len(), 1);
    let entry = entries[0].as_deref().unwrap();
    assert!(entry.contains(r#""name":"claude""#), "{entry}");
    assert!(entry.contains(r#""kind":"sorter""#), "{entry}");
    assert!(!entry.contains("hash"), "{entry}");
    assert!(!entry.contains(created.key.expose()), "{entry}");
}

#[tokio::test]
async fn the_created_key_is_shown_in_the_answer_and_nowhere_in_its_debug_form() {
    let fixture = fixture();
    let created = create(&fixture, "claude", KeyKind::Full).await.unwrap();
    let key = created.key.expose().to_owned();
    let json = serde_json::to_value(&created).unwrap();
    assert_eq!(
        json,
        serde_json::json!({"id": created.id, "name": "claude", "kind": "full", "key": key})
    );
    assert!(!format!("{created:?}").contains(&key));
}

#[tokio::test]
async fn a_key_name_is_never_reused_even_after_its_key_is_removed() {
    let fixture = fixture();
    let first = create(&fixture, "claude", KeyKind::Full).await.unwrap();
    assert_eq!(
        create(&fixture, "claude", KeyKind::ReadOnly)
            .await
            .unwrap_err()
            .code(),
        "key_name_taken"
    );
    remove(&fixture, first.id).await.unwrap();
    assert_eq!(
        create(&fixture, "claude", KeyKind::Full)
            .await
            .unwrap_err()
            .code(),
        "key_name_taken"
    );
    assert_eq!(
        batches(&fixture.path),
        [owner_batch("create_key"), owner_batch("remove_key")]
    );
}

#[tokio::test]
async fn a_key_name_is_1_to_40_letters_digits_dots_hyphens_or_underscores() {
    let fixture = fixture();
    let longest = "a".repeat(40);
    for name in [
        "c",
        "claude-code",
        "sorter.laptop_2",
        "ABC",
        longest.as_str(),
    ] {
        create(&fixture, name, KeyKind::Full).await.unwrap();
    }
    let too_long = "a".repeat(41);
    for name in [
        "",
        too_long.as_str(),
        "two words",
        "line\nbreak",
        "tab\t",
        "café",
        "agent=x",
        "a\u{202e}b",
    ] {
        assert_eq!(
            create(&fixture, name, KeyKind::Full)
                .await
                .unwrap_err()
                .code(),
            "key_name_invalid",
            "{name:?}"
        );
    }
    assert_eq!(batches(&fixture.path).len(), 5);
}

#[tokio::test]
async fn removing_a_key_is_one_owner_batch_and_removing_it_again_changes_nothing() {
    let fixture = fixture();
    let created = create(&fixture, "claude", KeyKind::Full).await.unwrap();
    assert_eq!(
        remove(&fixture, created.id).await.unwrap(),
        RemovedKey { removed: true }
    );
    assert_eq!(
        remove(&fixture, created.id).await.unwrap(),
        RemovedKey { removed: false }
    );
    assert_eq!(
        batches(&fixture.path),
        [owner_batch("create_key"), owner_batch("remove_key")]
    );
    let listed = list(&fixture, None).await;
    assert_eq!(listed.keys[0].removed_at, Some(now()));
}

#[tokio::test]
async fn removing_a_key_that_does_not_exist_is_refused() {
    let fixture = fixture();
    assert_eq!(
        remove(&fixture, KeyId(7)).await.unwrap_err().code(),
        "key_not_found"
    );
    assert!(batches(&fixture.path).is_empty());
}

#[tokio::test]
async fn the_list_holds_every_key_removed_ones_included_and_never_a_key_or_hash() {
    let fixture = fixture();
    let first = create(&fixture, "claude", KeyKind::Full).await.unwrap();
    let second = create(&fixture, "sorter", KeyKind::Sorter).await.unwrap();
    remove(&fixture, first.id).await.unwrap();
    let listed = list(&fixture, None).await;
    assert_eq!(listed.total, 2);
    assert_eq!(listed.cursor, None);
    assert_eq!(
        listed.keys,
        [
            KeyEntry {
                id: first.id,
                name: "claude".to_owned(),
                kind: KeyKind::Full,
                created_at: now(),
                removed_at: Some(now()),
            },
            KeyEntry {
                id: second.id,
                name: "sorter".to_owned(),
                kind: KeyKind::Sorter,
                created_at: now(),
                removed_at: None,
            },
        ]
    );
    let json = serde_json::to_string(&listed).unwrap();
    assert!(!json.contains("hash"), "{json}");
    assert!(!json.contains(first.key.expose()), "{json}");
    assert!(!json.contains(second.key.expose()), "{json}");
}

#[tokio::test]
async fn the_list_returns_50_keys_a_page_with_a_cursor_to_the_next() {
    let fixture = fixture();
    for index in 0..101 {
        create(&fixture, &format!("agent-{index}"), KeyKind::ReadOnly)
            .await
            .unwrap();
    }
    let mut names = Vec::new();
    let mut cursor = None;
    let mut pages = 0;
    loop {
        let page = list(&fixture, cursor).await;
        assert_eq!(page.total, 101);
        assert!(page.keys.len() <= 50);
        names.extend(page.keys.into_iter().map(|key| key.name));
        pages += 1;
        match page.cursor {
            Some(next) => cursor = Some(next),
            None => break,
        }
    }
    assert_eq!(pages, 3);
    let expected: Vec<String> = (0..101).map(|index| format!("agent-{index}")).collect();
    assert_eq!(names, expected);
}

#[tokio::test]
async fn an_agent_request_s_key_is_found_by_its_hash() {
    let fixture = fixture();
    let created = create(&fixture, "claude", KeyKind::Sorter).await.unwrap();
    assert_eq!(
        check(&fixture, created.key.expose()).await.unwrap(),
        Agent {
            id: created.id,
            name: "claude".to_owned(),
            kind: KeyKind::Sorter,
        }
    );
}

#[tokio::test]
async fn a_request_with_no_key_an_unknown_key_or_a_removed_key_is_refused() {
    let fixture = fixture();
    let created = create(&fixture, "claude", KeyKind::Full).await.unwrap();
    let key = created.key.expose().to_owned();
    let missing = authenticate(&fixture.database, None).await.unwrap_err();
    assert_eq!(missing.code(), "key_missing");
    let hex = key.strip_prefix("bagang_full_").unwrap();
    for unknown in [
        String::new(),
        "bagang_full_".to_owned(),
        format!("bagang_readonly_{hex}"),
        format!("{key}0"),
        key.to_uppercase(),
        format!(" {key}"),
    ] {
        assert_eq!(
            check(&fixture, &unknown).await.unwrap_err().code(),
            "key_unknown",
            "{unknown:?}"
        );
    }
    remove(&fixture, created.id).await.unwrap();
    let removed = check(&fixture, &key).await.unwrap_err();
    assert_eq!(removed.code(), "key_removed");
    assert!(removed.to_string().contains("claude"), "{removed}");
    assert!(!removed.to_string().contains(&key));
}
