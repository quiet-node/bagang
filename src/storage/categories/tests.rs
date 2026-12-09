use super::fold;
use crate::storage::{CategoryKind, DATABASE_FILE, StorageError, open, testing};

#[test]
fn a_name_is_folded_ignoring_upper_and_lower_case_beyond_ascii() {
    for (a, b) in [
        ("Groceries", "gROCERIES"),
        ("Café", "CAFÉ"),
        ("Straße", "STRASSE"),
        ("ΟΔΟΣ", "οδος"),
    ] {
        assert_eq!(fold(a), fold(b), "{a} and {b}");
    }
    assert_ne!(fold("Cafe"), fold("Café"));
}

#[test]
fn every_starter_category_is_stored_with_its_folded_name_and_none_is_merged() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(DATABASE_FILE);
    drop(open(&path).unwrap());
    let stored = testing::folded_names(&path);
    assert!(!stored.is_empty());
    for (name, folded, merged_into) in stored {
        assert_eq!(folded, fold(&name), "{name}");
        assert_eq!(merged_into, None, "{name}");
    }
    let kinds: std::collections::BTreeSet<String> = testing::categories(&path)
        .into_iter()
        .map(|(_, _, kind)| kind)
        .collect();
    assert_eq!(
        kinds.into_iter().collect::<Vec<_>>(),
        ["income", "spending", "transfer"]
    );
}

#[test]
fn a_stored_kind_is_read_back_and_an_unknown_one_is_an_internal_error() {
    assert_eq!(
        CategoryKind::stored("transfer").unwrap(),
        CategoryKind::Transfer
    );
    assert!(matches!(
        CategoryKind::stored("savings"),
        Err(StorageError::Internal(_))
    ));
}
