use super::{Cents, Overflow, ParseAmountError};
use proptest::prelude::*;

/// Writes a count of cents as decimal text with exactly two decimal places, using integer steps only.
fn two_places(count: i64) -> String {
    let magnitude = count.unsigned_abs();
    let sign = if count < 0 { "-" } else { "" };
    format!("{sign}{}.{:02}", magnitude / 100, magnitude % 100)
}

#[test]
fn parses_exact_cents() {
    for (text, count) in [
        ("12.34", 1234),
        ("-12.34", -1234),
        ("12", 1200),
        ("12.3", 1230),
        ("-12.3", -1230),
        ("0.05", 5),
        ("-0.05", -5),
        ("0", 0),
        ("-0", 0),
        ("-0.00", 0),
        ("007.50", 750),
        ("92233720368547758.07", i64::MAX),
        ("-92233720368547758.08", i64::MIN),
    ] {
        assert_eq!(text.parse::<Cents>(), Ok(Cents::new(count)), "{text}");
    }
}

#[test]
fn refuses_more_than_two_decimal_places() {
    for text in ["12.345", "0.001", "-0.000", "1.10000"] {
        assert_eq!(
            text.parse::<Cents>(),
            Err(ParseAmountError::TooManyDecimals),
            "{text}"
        );
    }
}

#[test]
fn refuses_an_amount_outside_the_range() {
    for text in [
        "92233720368547758.08",
        "-92233720368547758.09",
        "100000000000000000000",
    ] {
        assert_eq!(
            text.parse::<Cents>(),
            Err(ParseAmountError::OutOfRange),
            "{text}"
        );
    }
}

#[test]
fn refuses_text_that_is_not_a_plain_decimal_amount() {
    assert_eq!("".parse::<Cents>(), Err(ParseAmountError::Empty));
    for text in [
        "-", ".5", "12.", "+12", " 12", "12 ", "1,234.00", "1e3", "12.a", "1.2.3", "--1", "0x10",
        "١٢", "12.-5", "NaN", "inf",
    ] {
        assert_eq!(
            text.parse::<Cents>(),
            Err(ParseAmountError::Malformed),
            "{text}"
        );
    }
}

#[test]
fn a_parse_error_never_repeats_the_text() {
    for text in ["SECRET-TEXT", "1.2345", "99999999999999999999"] {
        let error = text.parse::<Cents>().unwrap_err();
        assert!(!error.to_string().contains(text), "{text}");
    }
}

#[test]
fn arithmetic_is_exact() {
    let a = Cents::new(1234);
    let b = Cents::new(-50_000);
    assert_eq!(a.checked_add(b), Ok(Cents::new(-48_766)));
    assert_eq!(a.checked_sub(b), Ok(Cents::new(51_234)));
    assert_eq!(b.checked_neg(), Ok(Cents::new(50_000)));
    assert_eq!(Cents::ZERO.count(), 0);
    assert_eq!(a.count(), 1234);
}

#[test]
fn overflow_is_an_error_never_a_wrapped_value() {
    assert_eq!(
        Cents::new(i64::MAX).checked_add(Cents::new(1)),
        Err(Overflow)
    );
    assert_eq!(
        Cents::new(i64::MIN).checked_add(Cents::new(-1)),
        Err(Overflow)
    );
    assert_eq!(
        Cents::new(i64::MIN).checked_sub(Cents::new(1)),
        Err(Overflow)
    );
    assert_eq!(
        Cents::new(i64::MAX).checked_sub(Cents::new(-1)),
        Err(Overflow)
    );
    assert_eq!(Cents::new(i64::MIN).checked_neg(), Err(Overflow));
}

proptest! {
    #[test]
    fn decimal_text_becomes_the_exact_count(count in any::<i64>()) {
        prop_assert_eq!(two_places(count).parse::<Cents>(), Ok(Cents::new(count)));
    }

    #[test]
    fn one_decimal_place_is_read_as_tenths(tenths in -922_337_203_685_477_580_i64..=922_337_203_685_477_580) {
        let magnitude = tenths.unsigned_abs();
        let sign = if tenths < 0 { "-" } else { "" };
        let text = format!("{sign}{}.{}", magnitude / 10, magnitude % 10);
        prop_assert_eq!(text.parse::<Cents>(), Ok(Cents::new(tenths * 10)));
    }

    #[test]
    fn more_than_two_decimal_places_is_refused(count in any::<i64>(), extra in "[0-9]{1,6}") {
        let text = format!("{}{extra}", two_places(count));
        prop_assert_eq!(text.parse::<Cents>(), Err(ParseAmountError::TooManyDecimals));
    }

    #[test]
    fn checked_add_matches_wide_arithmetic(a in any::<i64>(), b in any::<i64>()) {
        let wide = i128::from(a) + i128::from(b);
        let expected = i64::try_from(wide).map(Cents::new).map_err(|_| Overflow);
        prop_assert_eq!(Cents::new(a).checked_add(Cents::new(b)), expected);
    }

    #[test]
    fn checked_sub_matches_wide_arithmetic(a in any::<i64>(), b in any::<i64>()) {
        let wide = i128::from(a) - i128::from(b);
        let expected = i64::try_from(wide).map(Cents::new).map_err(|_| Overflow);
        prop_assert_eq!(Cents::new(a).checked_sub(Cents::new(b)), expected);
    }
}

#[test]
fn a_large_amount_is_large() {
    assert!(Cents::new(2_000_000).is_large());
}
