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

#[test]
fn a_capital_sharp_s_folds_with_its_lower_case_and_upper_case_spellings() {
    assert_eq!(fold("\u{1e9e}"), "ss");
    for name in ["Stra\u{1e9e}e", "STRA\u{1e9e}E", "Stra\u{df}e", "STRASSE"] {
        assert_eq!(fold(name), "strasse", "{name:?}");
    }
}

#[test]
fn each_sigma_folds_to_the_same_letter_wherever_it_stands() {
    for name in ["ΟΔΟΣ", "οδος", "οδοσ", "Σ ΟΔΟΣ"] {
        assert!(!fold(name).contains('ς'), "{name:?}");
    }
    assert_eq!(fold("ΟΔΟΣ"), "οδοσ");
}

/// Every Unicode scalar value on its own: a second fold changes nothing.
#[test]
fn the_fold_of_every_character_is_stable() {
    for c in (0..=0x10_ffff_u32).filter_map(char::from_u32) {
        let folded = fold(&c.to_string());
        assert_eq!(fold(&folded), folded, "{c:?}");
    }
}
