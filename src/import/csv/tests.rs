use super::{
    AmountColumns, CsvError, DateFormat, Layout, Problem, Row, SignRule, Unreadable, parse,
};
use crate::bank_text::BankText;
use crate::money::{Cents, ParseAmountError};
use jiff::civil::{Date, date};
use proptest::prelude::*;

/// A layout with one amount column, `Amount`, under the given sign rule.
fn signed(sign: SignRule) -> Layout {
    Layout {
        currency: "USD".to_owned(),
        date_column: "Date".to_owned(),
        date_format: DateFormat::YearMonthDay,
        description_column: "Description".to_owned(),
        amount: AmountColumns::Signed {
            column: "Amount".to_owned(),
            sign,
        },
    }
}

/// A layout with a `Debit` column and a `Credit` column.
fn debit_credit() -> Layout {
    Layout {
        amount: AmountColumns::DebitCredit {
            debit: "Debit".to_owned(),
            credit: "Credit".to_owned(),
        },
        ..signed(SignRule::PositiveLeft)
    }
}

fn row(date: Date, description: &str, cents: i64) -> Row {
    Row {
        date,
        description: BankText::new(description.to_owned()),
        amount: Cents::new(cents),
    }
}

fn unreadable<const N: usize>(rows: [(u64, Problem); N]) -> Result<Vec<Row>, CsvError> {
    Err(CsvError::UnreadableRows(
        rows.into_iter()
            .map(|(row, problem)| Unreadable { row, problem })
            .collect(),
    ))
}

/// Parses a file with one `Date` column in the given format, for the date tests.
fn date_of(format: DateFormat, text: &str) -> Result<Vec<Row>, CsvError> {
    let layout = Layout {
        date_format: format,
        ..signed(SignRule::PositiveLeft)
    };
    parse(
        format!("Date,Description,Amount\n{text},Coffee,4.50\n").as_bytes(),
        &layout,
    )
}

#[test]
fn reads_one_amount_column_where_positive_means_money_left() {
    let file = b"Date,Description,Amount\n2026-12-01,Coffee,4.50\n2026-12-02,Salary,-2500.00\n";
    assert_eq!(
        parse(file, &signed(SignRule::PositiveLeft)),
        Ok(vec![
            row(date(2026, 12, 1), "Coffee", 450),
            row(date(2026, 12, 2), "Salary", -250_000),
        ])
    );
}

#[test]
fn reverses_one_amount_column_where_positive_means_money_entered() {
    let file = b"Date,Description,Amount\n2026-12-01,Coffee,-4.50\n2026-12-02,Salary,2500.00\n";
    assert_eq!(
        parse(file, &signed(SignRule::PositiveEntered)),
        Ok(vec![
            row(date(2026, 12, 1), "Coffee", 450),
            row(date(2026, 12, 2), "Salary", -250_000),
        ])
    );
}

#[test]
fn stores_a_debit_as_positive_and_a_credit_as_negative() {
    let file =
        b"Date,Description,Debit,Credit\n2026-12-01,Coffee,4.50,\n2026-12-02,Refund,,12.00\n";
    assert_eq!(
        parse(file, &debit_credit()),
        Ok(vec![
            row(date(2026, 12, 1), "Coffee", 450),
            row(date(2026, 12, 2), "Refund", -1200),
        ])
    );
}

#[test]
fn refuses_a_currency_other_than_usd_before_reading_the_file() {
    for currency in ["EUR", "usd", "US$", "", "USD "] {
        let layout = Layout {
            currency: currency.to_owned(),
            ..signed(SignRule::PositiveLeft)
        };
        assert_eq!(
            parse(
                b"Date,Description,Amount\n2026-12-01,Coffee,4.50\n",
                &layout
            ),
            Err(CsvError::CurrencyNotUsd),
            "{currency:?}"
        );
        assert_eq!(parse(b"", &layout), Err(CsvError::CurrencyNotUsd));
    }
}

#[test]
fn refuses_a_row_with_an_amount_in_both_or_neither_column() {
    let file = b"Date,Description,Debit,Credit\n\
        2026-12-01,Both,4.50,1.00\n\
        2026-12-02,Neither,,\n\
        2026-12-03,Zero counts as an amount,4.50,0.00\n\
        2026-12-04,Fine,1.00,\n";
    assert_eq!(
        parse(file, &debit_credit()),
        unreadable([
            (2, Problem::BothAmounts),
            (3, Problem::NoAmount),
            (4, Problem::BothAmounts),
        ])
    );
}

#[test]
fn refuses_a_negative_number_in_the_debit_column() {
    let file =
        b"Date,Description,Debit,Credit\n2026-12-01,Coffee,4.50,\n2026-12-02,Refund,-12.00,\n";
    assert_eq!(
        parse(file, &debit_credit()),
        unreadable([(3, Problem::NegativeInColumn)])
    );
}

#[test]
fn refuses_a_negative_number_in_the_credit_column() {
    let file =
        b"Date,Description,Debit,Credit\n2026-12-01,Salary,,-2500.00\n2026-12-02,Coffee,4.50,\n";
    assert_eq!(
        parse(file, &debit_credit()),
        unreadable([(2, Problem::NegativeInColumn)])
    );
}

#[test]
fn a_minus_sign_on_zero_is_still_a_negative_number_in_a_debit_or_credit_column() {
    let file = b"Date,Description,Debit,Credit\n2026-12-01,A,-0.00,\n2026-12-02,B,,-0\n";
    assert_eq!(
        parse(file, &debit_credit()),
        unreadable([
            (2, Problem::NegativeInColumn),
            (3, Problem::NegativeInColumn)
        ])
    );
}

#[test]
fn refuses_an_amount_with_more_than_two_decimal_places() {
    let file = b"Date,Description,Amount\n2026-12-01,Coffee,4.505\n";
    assert_eq!(
        parse(file, &signed(SignRule::PositiveLeft)),
        unreadable([(2, Problem::Amount(ParseAmountError::TooManyDecimals))])
    );
    let file = b"Date,Description,Debit,Credit\n2026-12-01,Coffee,,4.505\n";
    assert_eq!(
        parse(file, &debit_credit()),
        unreadable([(2, Problem::Amount(ParseAmountError::TooManyDecimals))])
    );
}

#[test]
fn refuses_an_amount_that_is_not_plain_decimal_text() {
    for text in [
        "$4.50",
        "\"1,234.56\"",
        "(4.50)",
        "+4.50",
        " 4.50",
        "4.50 ",
        "4.5e1",
        "--4",
    ] {
        let file = format!("Date,Description,Amount\n2026-12-01,Coffee,{text}\n");
        assert_eq!(
            parse(file.as_bytes(), &signed(SignRule::PositiveLeft)),
            unreadable([(2, Problem::Amount(ParseAmountError::Malformed))]),
            "{text}"
        );
    }
    let file = b"Date,Description,Amount\n2026-12-01,Coffee,\n";
    assert_eq!(
        parse(file, &signed(SignRule::PositiveLeft)),
        unreadable([(2, Problem::Amount(ParseAmountError::Empty))])
    );
}

#[test]
fn refuses_an_amount_whose_reversed_sign_is_out_of_range() {
    let file = b"Date,Description,Amount\n2026-12-01,Edge,-92233720368547758.08\n";
    assert_eq!(
        parse(file, &signed(SignRule::PositiveEntered)),
        unreadable([(2, Problem::Amount(ParseAmountError::OutOfRange))])
    );
    assert_eq!(
        parse(file, &signed(SignRule::PositiveLeft)),
        Ok(vec![row(date(2026, 12, 1), "Edge", i64::MIN)])
    );
}

#[test]
fn one_unreadable_row_refuses_the_whole_file_and_every_unreadable_row_is_named() {
    let file = b"Date,Description,Amount\n\
        2026-12-01,Good,1.00\n\
        2026-13-01,Bad date,1.00\n\
        2026-12-03,Good,1.00\n\
        2026-12-04,Bad amount,1.001\n\
        2026-12-05,Too many fields,1.00,extra\n";
    assert_eq!(
        parse(file, &signed(SignRule::PositiveLeft)),
        unreadable([
            (3, Problem::Date),
            (5, Problem::Amount(ParseAmountError::TooManyDecimals)),
            (6, Problem::FieldCount),
        ])
    );
}

#[test]
fn refuses_a_row_with_fewer_fields_than_the_header() {
    let file = b"Date,Description,Amount\n2026-12-01,Coffee\n";
    assert_eq!(
        parse(file, &signed(SignRule::PositiveLeft)),
        unreadable([(2, Problem::FieldCount)])
    );
}

#[test]
fn refuses_a_file_whose_header_lacks_a_stated_column() {
    for file in [
        &b"Posted,Description,Amount\n2026-12-01,Coffee,4.50\n"[..],
        b"Date,Memo,Amount\n2026-12-01,Coffee,4.50\n",
        b"Date,Description,Value\n2026-12-01,Coffee,4.50\n",
        b"date,Description,Amount\n2026-12-01,Coffee,4.50\n",
        b" Date,Description,Amount\n2026-12-01,Coffee,4.50\n",
    ] {
        assert_eq!(
            parse(file, &signed(SignRule::PositiveLeft)),
            unreadable([(1, Problem::ColumnMissing)])
        );
    }
    let file = b"Date,Description,Debit\n2026-12-01,Coffee,4.50\n";
    assert_eq!(
        parse(file, &debit_credit()),
        unreadable([(1, Problem::ColumnMissing)])
    );
}

#[test]
fn refuses_a_file_whose_header_repeats_a_stated_column() {
    let file = b"Date,Description,Amount,Amount\n2026-12-01,Coffee,4.50,4.50\n";
    assert_eq!(
        parse(file, &signed(SignRule::PositiveLeft)),
        unreadable([(1, Problem::ColumnRepeated)])
    );
}

#[test]
fn ignores_a_repeated_column_the_command_does_not_name() {
    let file = b"Date,Description,Amount,Notes,Notes\n2026-12-01,Coffee,4.50,a,b\n";
    assert_eq!(
        parse(file, &signed(SignRule::PositiveLeft)),
        Ok(vec![row(date(2026, 12, 1), "Coffee", 450)])
    );
}

#[test]
fn refuses_a_file_with_no_header() {
    for file in [&b""[..], b"\n", b"\r\n\r\n", b"\xEF\xBB\xBF"] {
        assert_eq!(
            parse(file, &signed(SignRule::PositiveLeft)),
            unreadable([(1, Problem::NoHeader)]),
            "{file:?}"
        );
    }
}

#[test]
fn a_header_with_no_rows_reads_as_no_rows() {
    assert_eq!(
        parse(
            b"Date,Description,Amount\n",
            &signed(SignRule::PositiveLeft)
        ),
        Ok(vec![])
    );
    assert_eq!(
        parse(b"Date,Description,Amount", &signed(SignRule::PositiveLeft)),
        Ok(vec![])
    );
}

#[test]
fn reads_columns_by_header_name_in_any_order_and_ignores_other_columns() {
    let file = b"Amount,Type,Description,Balance,Date\n4.50,DEBIT,Coffee,95.50,2026-12-01\n";
    assert_eq!(
        parse(file, &signed(SignRule::PositiveLeft)),
        Ok(vec![row(date(2026, 12, 1), "Coffee", 450)])
    );
}

#[test]
fn skips_a_utf8_byte_order_mark_before_the_header() {
    let file = b"\xEF\xBB\xBFDate,Description,Amount\n2026-12-01,Coffee,4.50\n";
    assert_eq!(
        parse(file, &signed(SignRule::PositiveLeft)),
        Ok(vec![row(date(2026, 12, 1), "Coffee", 450)])
    );
}

#[test]
fn reads_quoted_fields_and_crlf_line_ends() {
    let file = b"\"Date\",\"Description\",\"Amount\"\r\n\
        \"2026-12-01\",\"Coffee, large\",\"4.50\"\r\n\
        2026-12-02,\"Say \"\"hi\"\"\",1.00\r\n";
    assert_eq!(
        parse(file, &signed(SignRule::PositiveLeft)),
        Ok(vec![
            row(date(2026, 12, 1), "Coffee, large", 450),
            row(date(2026, 12, 2), "Say \"hi\"", 100),
        ])
    );
}

#[test]
fn names_a_row_by_the_line_it_starts_on() {
    let file = b"Date,Description,Amount\n\
        2026-12-01,Coffee,1.00\n\
        \n\
        \r\n\
        2026-12-02,After blank lines,1.001\n";
    assert_eq!(
        parse(file, &signed(SignRule::PositiveLeft)),
        unreadable([(5, Problem::Amount(ParseAmountError::TooManyDecimals))])
    );
}

#[test]
fn refuses_a_line_end_inside_a_quoted_field() {
    let file = b"Date,Description,Amount\n\
        2026-12-01,\"Two\nlines\",1.00\n\
        2026-12-02,Cake,2.00\n";
    assert_eq!(
        parse(file, &signed(SignRule::PositiveLeft)),
        unreadable([(2, Problem::Quoting), (3, Problem::Quoting)])
    );
    let file = b"Date,Description,Amount\r\n2026-12-01,\"Two\r\nlines\",1.00\r\n";
    assert_eq!(
        parse(file, &signed(SignRule::PositiveLeft)),
        unreadable([(2, Problem::Quoting), (3, Problem::Quoting)])
    );
}

#[test]
fn a_stray_quote_never_joins_rows_with_a_later_quote() {
    let file = b"Date,Description,Amount\n\
        2026-12-01,\"BEST DINER,4.50\n\
        2026-12-02,TV 55\",3.00\n";
    assert_eq!(
        parse(file, &signed(SignRule::PositiveLeft)),
        unreadable([(2, Problem::Quoting), (3, Problem::Quoting)])
    );
}

#[test]
fn reads_on_from_the_next_line_after_a_quoted_field_left_open() {
    let file = b"Date,Description,Amount\n\
        2026-12-01,\"Tea,3.00\n\
        2026-12-02,Cake,2.001\n";
    assert_eq!(
        parse(file, &signed(SignRule::PositiveLeft)),
        unreadable([
            (2, Problem::Quoting),
            (3, Problem::Amount(ParseAmountError::TooManyDecimals)),
        ])
    );
}

#[test]
fn counts_lines_ended_by_crlf_or_a_lone_cr() {
    let crlf = b"Date,Description,Amount\r\n2026-12-01,A,1.00\r\n\r\n2026-12-02,B,1.001\r\n";
    let cr = b"Date,Description,Amount\r2026-12-01,A,1.00\r\r2026-12-02,B,1.001\r";
    for file in [&crlf[..], cr] {
        assert_eq!(
            parse(file, &signed(SignRule::PositiveLeft)),
            unreadable([(4, Problem::Amount(ParseAmountError::TooManyDecimals))])
        );
    }
}

#[test]
fn names_the_line_of_a_header_after_blank_lines() {
    let file = b"\n\r\nPosted,Description,Amount\n2026-12-01,Coffee,4.50\n";
    assert_eq!(
        parse(file, &signed(SignRule::PositiveLeft)),
        unreadable([(3, Problem::ColumnMissing)])
    );
}

#[test]
fn refuses_a_stray_quote_instead_of_joining_rows() {
    let file = b"Date,Description,Amount\n\
        2026-12-01,\"BEST DINER,4.50\n\
        2026-12-02,Tea,3.00\n\
        2026-12-03,\"12 PIPE,2.00\n";
    assert_eq!(
        parse(file, &signed(SignRule::PositiveLeft)),
        unreadable([(2, Problem::Quoting), (4, Problem::Quoting)])
    );
}

#[test]
fn refuses_a_quote_that_rfc_4180_does_not_allow() {
    for row in [
        "2026-12-01,\"Coffee\"Shop,4.50",
        "2026-12-01,Coffee,\"4\"50",
        "2026-12-01,Cof\"fee,4.50",
        "2026-12-01,Coffee,4.50\"",
        "2026-12-01,Tea,\"12",
        "2026-12-01,\"Tea,12\n",
    ] {
        let file = format!("Date,Description,Amount\n{row}");
        assert_eq!(
            parse(file.as_bytes(), &signed(SignRule::PositiveLeft)),
            unreadable([(2, Problem::Quoting)]),
            "{row}"
        );
    }
}

#[test]
fn reads_on_after_a_misplaced_quote_from_the_next_line() {
    let file = b"Date,Description,Amount\n\
        2026-12-01,Cof\"fee,4.50\n\
        2026-12-02,Tea,3.001\n\
        2026-12-03,Cake,2.00\n";
    assert_eq!(
        parse(file, &signed(SignRule::PositiveLeft)),
        unreadable([
            (2, Problem::Quoting),
            (3, Problem::Amount(ParseAmountError::TooManyDecimals)),
        ])
    );
}

#[test]
fn refuses_a_header_with_a_misplaced_quote() {
    let file = b"Date,\"Description\"x,Amount\n2026-12-01,Coffee,4.50\n";
    assert_eq!(
        parse(file, &signed(SignRule::PositiveLeft)),
        unreadable([(1, Problem::Quoting)])
    );
}

#[test]
fn counts_lines_after_a_byte_order_mark() {
    let file = b"\xEF\xBB\xBF\nPosted,Description,Amount\n2026-12-01,Coffee,4.50\n";
    assert_eq!(
        parse(file, &signed(SignRule::PositiveLeft)),
        unreadable([(2, Problem::ColumnMissing)])
    );
}

#[test]
fn keeps_the_description_exactly_as_received() {
    let file = "Date,Description,Amount\n2026-12-01,  Café  <b>x</b>\t,4.50\n2026-12-02,,1.00\n";
    assert_eq!(
        parse(file.as_bytes(), &signed(SignRule::PositiveLeft)),
        Ok(vec![
            row(date(2026, 12, 1), "  Café  <b>x</b>\t", 450),
            row(date(2026, 12, 2), "", 100),
        ])
    );
}

#[test]
fn refuses_a_description_that_is_not_utf8() {
    let file = b"Date,Description,Amount\n2026-12-01,Caf\xE9,4.50\n";
    assert_eq!(
        parse(file, &signed(SignRule::PositiveLeft)),
        unreadable([(2, Problem::DescriptionNotText)])
    );
}

#[test]
fn ignores_bytes_that_are_not_utf8_in_a_column_the_command_does_not_name() {
    let file = b"Date,Description,Amount,Notes\n2026-12-01,Coffee,4.50,\xFF\xFE\n";
    assert_eq!(
        parse(file, &signed(SignRule::PositiveLeft)),
        Ok(vec![row(date(2026, 12, 1), "Coffee", 450)])
    );
}

#[test]
fn reads_each_date_format() {
    for (format, text, expected) in [
        (DateFormat::YearMonthDay, "2026-12-09", date(2026, 12, 9)),
        (DateFormat::YearMonthDay, "2028-02-29", date(2028, 2, 29)),
        (DateFormat::MonthDayYear, "12/09/2026", date(2026, 12, 9)),
        (DateFormat::MonthDayYear, "1/5/2026", date(2026, 1, 5)),
        (DateFormat::MonthDayYear, "01/05/2026", date(2026, 1, 5)),
        (DateFormat::DayMonthYear, "09/12/2026", date(2026, 12, 9)),
        (DateFormat::DayMonthYear, "5/1/2026", date(2026, 1, 5)),
    ] {
        assert_eq!(
            date_of(format, text),
            Ok(vec![row(expected, "Coffee", 450)]),
            "{text}"
        );
    }
}

#[test]
fn refuses_a_date_not_in_the_stated_format() {
    for (format, text) in [
        (DateFormat::YearMonthDay, "2026-2-09"),
        (DateFormat::YearMonthDay, "2026-02-9"),
        (DateFormat::YearMonthDay, "2026/12/09"),
        (DateFormat::YearMonthDay, "12/09/2026"),
        (DateFormat::YearMonthDay, "26-12-09"),
        (DateFormat::YearMonthDay, "2026-12-09T00:00:00"),
        (DateFormat::YearMonthDay, " 2026-12-09"),
        (DateFormat::YearMonthDay, "+2026-12-09"),
        (DateFormat::YearMonthDay, ""),
        (DateFormat::MonthDayYear, "12/09/26"),
        (DateFormat::MonthDayYear, "2026-12-09"),
        (DateFormat::MonthDayYear, "12-09-2026"),
        (DateFormat::MonthDayYear, "012/09/2026"),
        (DateFormat::MonthDayYear, "12/09/02026"),
        (DateFormat::MonthDayYear, "/09/2026"),
        (DateFormat::MonthDayYear, "12/09/2026/"),
        (DateFormat::MonthDayYear, "+1/09/2026"),
        (DateFormat::DayMonthYear, "9/12/26"),
    ] {
        assert_eq!(
            date_of(format, text),
            unreadable([(2, Problem::Date)]),
            "{text}"
        );
    }
}

#[test]
fn refuses_a_date_that_does_not_exist() {
    for (format, text) in [
        (DateFormat::YearMonthDay, "2026-02-29"),
        (DateFormat::YearMonthDay, "2026-02-30"),
        (DateFormat::YearMonthDay, "2026-13-01"),
        (DateFormat::YearMonthDay, "2026-00-10"),
        (DateFormat::YearMonthDay, "2026-12-00"),
        (DateFormat::MonthDayYear, "13/01/2026"),
        (DateFormat::MonthDayYear, "04/31/2026"),
        (DateFormat::DayMonthYear, "01/13/2026"),
        (DateFormat::DayMonthYear, "31/04/2026"),
    ] {
        assert_eq!(
            date_of(format, text),
            unreadable([(2, Problem::Date)]),
            "{text}"
        );
    }
}

#[test]
fn the_same_text_reads_by_the_stated_order() {
    assert_eq!(
        date_of(DateFormat::MonthDayYear, "03/04/2026"),
        Ok(vec![row(date(2026, 3, 4), "Coffee", 450)])
    );
    assert_eq!(
        date_of(DateFormat::DayMonthYear, "03/04/2026"),
        Ok(vec![row(date(2026, 4, 3), "Coffee", 450)])
    );
}

/// The layout as an import command sends it, with every option stated.
fn full_layout() -> serde_json::Value {
    serde_json::json!({
        "currency": "USD",
        "date_column": "Date",
        "date_format": "MM/DD/YYYY",
        "description_column": "Description",
        "amount": { "signed": { "column": "Amount", "sign": "positive_entered" } },
    })
}

#[test]
fn a_command_states_every_option() {
    assert_eq!(
        serde_json::from_value::<Layout>(full_layout()).ok(),
        Some(Layout {
            currency: "USD".to_owned(),
            date_column: "Date".to_owned(),
            date_format: DateFormat::MonthDayYear,
            description_column: "Description".to_owned(),
            amount: AmountColumns::Signed {
                column: "Amount".to_owned(),
                sign: SignRule::PositiveEntered,
            },
        })
    );
    let debit_credit = serde_json::json!({
        "currency": "USD",
        "date_column": "Date",
        "date_format": "DD/MM/YYYY",
        "description_column": "Description",
        "amount": { "debit_credit": { "debit": "Debit", "credit": "Credit" } },
    });
    assert_eq!(
        serde_json::from_value::<Layout>(debit_credit)
            .ok()
            .map(|layout| layout.amount),
        Some(AmountColumns::DebitCredit {
            debit: "Debit".to_owned(),
            credit: "Credit".to_owned(),
        })
    );
    for (format, expected) in [
        ("YYYY-MM-DD", DateFormat::YearMonthDay),
        ("MM/DD/YYYY", DateFormat::MonthDayYear),
        ("DD/MM/YYYY", DateFormat::DayMonthYear),
    ] {
        assert_eq!(
            serde_json::from_value::<DateFormat>(serde_json::json!(format)).ok(),
            Some(expected)
        );
    }
}

#[test]
fn a_command_that_leaves_out_an_option_is_refused() {
    for field in [
        "currency",
        "date_column",
        "date_format",
        "description_column",
        "amount",
    ] {
        let mut layout = full_layout();
        if let Some(object) = layout.as_object_mut() {
            object.remove(field);
        }
        assert!(serde_json::from_value::<Layout>(layout).is_err(), "{field}");
    }
    for amount in [
        serde_json::json!({ "signed": { "column": "Amount" } }),
        serde_json::json!({ "signed": { "sign": "positive_left" } }),
        serde_json::json!({ "debit_credit": { "debit": "Debit" } }),
        serde_json::json!({ "debit_credit": { "credit": "Credit" } }),
        serde_json::json!({}),
        serde_json::json!("Amount"),
    ] {
        let mut layout = full_layout();
        layout["amount"] = amount.clone();
        assert!(
            serde_json::from_value::<Layout>(layout).is_err(),
            "{amount}"
        );
    }
}

#[test]
fn a_command_that_states_an_unknown_or_ambiguous_option_is_refused() {
    let mut layout = full_layout();
    layout["delimiter"] = serde_json::json!(";");
    assert!(serde_json::from_value::<Layout>(layout).is_err());

    let mut layout = full_layout();
    layout["amount"] = serde_json::json!({
        "signed": { "column": "Amount", "sign": "positive_left" },
        "debit_credit": { "debit": "Debit", "credit": "Credit" },
    });
    assert!(serde_json::from_value::<Layout>(layout).is_err());

    for (field, value) in [
        ("date_format", "MM/DD/YY"),
        ("date_format", "%Y-%m-%d"),
        ("date_format", "auto"),
    ] {
        let mut layout = full_layout();
        layout[field] = serde_json::json!(value);
        assert!(serde_json::from_value::<Layout>(layout).is_err(), "{value}");
    }
    for sign in ["positive", "auto", "PositiveLeft"] {
        let mut layout = full_layout();
        layout["amount"]["signed"]["sign"] = serde_json::json!(sign);
        assert!(serde_json::from_value::<Layout>(layout).is_err(), "{sign}");
    }
}

#[test]
fn a_reason_never_repeats_text_from_the_file() {
    let file = b"Date,Description,Amount\n2026-12-01,SECRET-MERCHANT,SECRET-AMOUNT\n";
    let Err(CsvError::UnreadableRows(rows)) = parse(file, &signed(SignRule::PositiveLeft)) else {
        panic!("the row is unreadable");
    };
    for unreadable in rows {
        assert!(!unreadable.problem.reason().contains("SECRET"));
    }
}

#[test]
fn every_problem_has_its_own_reason() {
    let problems = [
        Problem::NoHeader,
        Problem::Quoting,
        Problem::ColumnMissing,
        Problem::ColumnRepeated,
        Problem::FieldCount,
        Problem::Date,
        Problem::DescriptionNotText,
        Problem::Amount(ParseAmountError::Empty),
        Problem::Amount(ParseAmountError::Malformed),
        Problem::Amount(ParseAmountError::TooManyDecimals),
        Problem::Amount(ParseAmountError::OutOfRange),
        Problem::BothAmounts,
        Problem::NoAmount,
        Problem::NegativeInColumn,
    ];
    let mut reasons: Vec<&str> = problems.iter().map(Problem::reason).collect();
    reasons.sort_unstable();
    reasons.dedup();
    assert_eq!(reasons.len(), problems.len());
}

/// Bytes that look like CSV more often than arbitrary bytes do: separators, quotes, line ends, digits, and signs.
fn csv_like_bytes() -> impl Strategy<Value = Vec<u8>> {
    let alphabet = prop::sample::select(b",\"\r\n-./0123456789ADEUSabc \xEF\xBB\xBF\xFF".to_vec());
    prop::collection::vec(alphabet, 0..400)
}

fn any_layout() -> impl Strategy<Value = Layout> {
    let name = prop::sample::select(vec![
        "Date",
        "Description",
        "Amount",
        "Debit",
        "Credit",
        "",
        "\"",
    ]);
    let format = prop::sample::select(vec![
        DateFormat::YearMonthDay,
        DateFormat::MonthDayYear,
        DateFormat::DayMonthYear,
    ]);
    let sign = prop::sample::select(vec![SignRule::PositiveLeft, SignRule::PositiveEntered]);
    (
        prop::sample::select(vec!["USD", "EUR"]),
        name.clone(),
        format,
        name.clone(),
        name.clone(),
        name,
        prop::option::of(sign),
    )
        .prop_map(
            |(currency, date, date_format, description, first, second, sign)| Layout {
                currency: currency.to_owned(),
                date_column: date.to_owned(),
                date_format,
                description_column: description.to_owned(),
                amount: match sign {
                    Some(sign) => AmountColumns::Signed {
                        column: first.to_owned(),
                        sign,
                    },
                    None => AmountColumns::DebitCredit {
                        debit: first.to_owned(),
                        credit: second.to_owned(),
                    },
                },
            },
        )
}

/// Writes a count of cents as decimal text with exactly two decimal places, using integer steps only.
fn two_places(count: i64) -> String {
    let magnitude = count.unsigned_abs();
    let sign = if count < 0 { "-" } else { "" };
    format!("{sign}{}.{:02}", magnitude / 100, magnitude % 100)
}

/// Quotes a field as CSV does: inside double quotes, with each quote doubled.
fn quoted(text: &str) -> String {
    format!("\"{}\"", text.replace('"', "\"\""))
}

fn any_date() -> impl Strategy<Value = Date> {
    (1_i16..=9999, 1_i8..=12, 1_i8..=28).prop_map(|(year, month, day)| date(year, month, day))
}

/// Formats a date in the given format, padding to two digits as banks do.
fn written(format: DateFormat, date: Date) -> String {
    let (year, month, day) = (date.year(), date.month(), date.day());
    match format {
        DateFormat::YearMonthDay => format!("{year:04}-{month:02}-{day:02}"),
        DateFormat::MonthDayYear => format!("{month:02}/{day:02}/{year:04}"),
        DateFormat::DayMonthYear => format!("{day:02}/{month:02}/{year:04}"),
    }
}

/// The lines of a file that are not blank, after a byte order mark; a line ends at `\n`, `\r\n`, or a lone `\r`.
fn lines_not_blank(bytes: &[u8]) -> usize {
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    bytes
        .split(|byte| *byte == b'\n' || *byte == b'\r')
        .filter(|line| !line.is_empty())
        .count()
}

proptest! {
    #![proptest_config(crate::proptest_cases::config(256))]
    #[test]
    fn arbitrary_bytes_give_rows_or_a_refusal(bytes in prop::collection::vec(any::<u8>(), 0..400), layout in any_layout()) {
        let _ = parse(&bytes, &layout);
    }

    #[test]
    fn csv_like_bytes_give_rows_or_a_refusal(bytes in csv_like_bytes(), layout in any_layout()) {
        let _ = parse(&bytes, &layout);
    }

    #[test]
    fn every_line_after_the_header_is_one_row_when_the_file_is_read(bytes in csv_like_bytes(), layout in any_layout()) {
        if let Ok(rows) = parse(&bytes, &layout) {
            prop_assert_eq!(rows.len() + 1, lines_not_blank(&bytes));
        }
    }

    #[test]
    fn stray_quotes_in_descriptions_never_lose_a_row(
        rows in prop::collection::vec(("[a-z \",]{0,8}", 0_i64..100_000), 1..12),
    ) {
        let mut file = String::from("Date,Description,Amount\n");
        for (description, cents) in &rows {
            file.push_str(&format!("2026-12-01,{description},{}\n", two_places(*cents)));
        }
        if let Ok(read) = parse(file.as_bytes(), &signed(SignRule::PositiveLeft)) {
            prop_assert_eq!(read.len(), rows.len());
        }
    }

    #[test]
    fn a_refusal_names_rows_in_file_order(bytes in csv_like_bytes(), layout in any_layout()) {
        if let Err(CsvError::UnreadableRows(rows)) = parse(&bytes, &layout) {
            prop_assert!(!rows.is_empty());
            prop_assert!(rows.windows(2).all(|pair| pair[0].row < pair[1].row));
            prop_assert!(rows.iter().all(|unreadable| unreadable.row >= 1));
        }
    }

    #[test]
    fn written_rows_read_back_exactly_under_each_layout(
        rows in prop::collection::vec((any_date(), "[^\\r\\n]*", (i64::MIN + 1)..=i64::MAX), 0..20),
        format in prop::sample::select(vec![DateFormat::YearMonthDay, DateFormat::MonthDayYear, DateFormat::DayMonthYear]),
    ) {
        let expected: Vec<Row> = rows
            .iter()
            .map(|(date, description, cents)| row(*date, description, *cents))
            .collect();

        let mut left = String::from("Date,Description,Amount\n");
        let mut entered = left.clone();
        let mut split = String::from("Date,Description,Debit,Credit\n");
        for (date, description, cents) in &rows {
            let (date, description) = (written(format, *date), quoted(description));
            left.push_str(&format!("{date},{description},{}\n", two_places(*cents)));
            entered.push_str(&format!("{date},{description},{}\n", two_places(-*cents)));
            let (debit, credit) = if *cents >= 0 {
                (two_places(*cents), String::new())
            } else {
                (String::new(), two_places(-*cents))
            };
            split.push_str(&format!("{date},{description},{debit},{credit}\n"));
        }

        let with_format = |layout: Layout| Layout { date_format: format, ..layout };
        prop_assert_eq!(parse(left.as_bytes(), &with_format(signed(SignRule::PositiveLeft))), Ok(expected.clone()));
        prop_assert_eq!(parse(entered.as_bytes(), &with_format(signed(SignRule::PositiveEntered))), Ok(expected.clone()));
        prop_assert_eq!(parse(split.as_bytes(), &with_format(debit_credit())), Ok(expected));
    }
}
