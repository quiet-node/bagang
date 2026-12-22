use super::{Field, Parsed, Problem, Refusal, Row, Unreadable, parse};
use crate::bank_text::BankText;
use crate::money::Cents;
use jiff::civil::date;
use proptest::prelude::*;

/// The header of an OFX 1 file, which is SGML: a leaf element has no end tag.
const SGML_HEADER: &str = "OFXHEADER:100\nDATA:OFXSGML\nVERSION:102\nSECURITY:NONE\nENCODING:USASCII\nCHARSET:1252\nCOMPRESSION:NONE\nOLDFILEUID:NONE\nNEWFILEUID:NONE\n\n";

/// The header of an OFX 2 file, which is XML.
const XML_HEADER: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"no\"?>\n<?OFX OFXHEADER=\"200\" VERSION=\"220\" SECURITY=\"NONE\" OLDFILEUID=\"NONE\" NEWFILEUID=\"NONE\"?>\n";

/// One part of a transaction: a leaf element and its text, or text written into the file as it is.
#[derive(Clone, Debug)]
enum Part {
    Leaf(&'static str, String),
    Raw(String),
}

fn leaf(tag: &'static str, text: &str) -> Part {
    Part::Leaf(tag, text.to_owned())
}

fn raw(text: &str) -> Part {
    Part::Raw(text.to_owned())
}

/// A transaction with the given `TRNAMT`, `DTPOSTED`, `FITID`, and `NAME`.
fn transaction(amount: &str, posted: &str, id: &str, name: &str) -> Vec<Part> {
    vec![
        leaf("TRNTYPE", "OTHER"),
        leaf("DTPOSTED", posted),
        leaf("TRNAMT", amount),
        leaf("FITID", id),
        leaf("NAME", name),
    ]
}

/// Whether leaf elements carry an end tag (OFX 2) or not (OFX 1).
#[derive(Clone, Copy, Debug)]
enum Style {
    Sgml,
    Xml,
}

fn render_leaf(style: Style, tag: &str, text: &str) -> String {
    match style {
        Style::Sgml => format!("<{tag}>{text}\n"),
        Style::Xml => format!("<{tag}>{text}</{tag}>\n"),
    }
}

fn render_parts(style: Style, parts: &[Part]) -> String {
    parts
        .iter()
        .map(|part| match part {
            Part::Leaf(tag, text) => render_leaf(style, tag, text),
            Part::Raw(text) => text.clone(),
        })
        .collect()
}

/// The `<STMTRS>` aggregate of a checking account, with the given `CURDEF` and transactions.
fn statement(style: Style, curdef: Option<&str>, transactions: &[Vec<Part>]) -> String {
    let curdef = curdef.map_or_else(String::new, |code| render_leaf(style, "CURDEF", code));
    let account = [
        render_leaf(style, "BANKID", "000000000"),
        render_leaf(style, "ACCTID", "0000"),
        render_leaf(style, "ACCTTYPE", "CHECKING"),
    ]
    .concat();
    let list: String = transactions
        .iter()
        .map(|parts| format!("<STMTTRN>\n{}</STMTTRN>\n", render_parts(style, parts)))
        .collect();
    format!(
        "<STMTRS>\n{curdef}<BANKACCTFROM>\n{account}</BANKACCTFROM>\n<BANKTRANLIST>\n{}{}{list}</BANKTRANLIST>\n<LEDGERBAL>\n{}{}</LEDGERBAL>\n</STMTRS>\n",
        render_leaf(style, "DTSTART", "20261101"),
        render_leaf(style, "DTEND", "20261201"),
        render_leaf(style, "BALAMT", "100.00"),
        render_leaf(style, "DTASOF", "20261201"),
    )
}

/// A whole file holding the given statement aggregates, or other text, inside its bank message set.
fn file_with(style: Style, statements: &str) -> String {
    let header = match style {
        Style::Sgml => SGML_HEADER,
        Style::Xml => XML_HEADER,
    };
    let status = format!(
        "<STATUS>\n{}{}</STATUS>\n",
        render_leaf(style, "CODE", "0"),
        render_leaf(style, "SEVERITY", "INFO")
    );
    format!(
        "{header}<OFX>\n<SIGNONMSGSRSV1>\n<SONRS>\n{status}{}{}</SONRS>\n</SIGNONMSGSRSV1>\n<BANKMSGSRSV1>\n<STMTTRNRS>\n{}{status}{statements}</STMTTRNRS>\n</BANKMSGSRSV1>\n</OFX>\n",
        render_leaf(style, "DTSERVER", "20261205120000"),
        render_leaf(style, "LANGUAGE", "ENG"),
        render_leaf(style, "TRNUID", "1"),
    )
}

/// A whole OFX 1 file in US dollars holding the given transactions.
fn sgml_file(transactions: &[Vec<Part>]) -> String {
    file_with(
        Style::Sgml,
        &statement(Style::Sgml, Some("USD"), transactions),
    )
}

fn parsed(file: &str) -> Parsed {
    parse(file.as_bytes()).unwrap()
}

fn row(id: &str, posted: jiff::civil::Date, count: i64, description: &str) -> Row {
    Row {
        id: id.to_owned(),
        posted,
        amount: Cents::new(count),
        description: BankText::new(description.to_owned()),
    }
}

/// The problem of the one transaction of a file, which must be unreadable.
fn problem_of(parts: Vec<Part>) -> Problem {
    let parsed = parsed(&sgml_file(&[parts]));
    assert!(parsed.rows.is_empty(), "{parsed:?}");
    match parsed.unreadable.as_slice() {
        [unreadable] => unreadable.problem,
        other => panic!("{other:?}"),
    }
}

/// The 1-based line of the `nth` (1-based) `<STMTTRN>` tag of a file.
fn line_of_transaction(file: &str, nth: usize) -> usize {
    file.lines()
        .enumerate()
        .filter(|(_, line)| line.contains("<STMTTRN>"))
        .nth(nth - 1)
        .map(|(index, _)| index + 1)
        .unwrap()
}

/// Writes a count of cents as decimal text with exactly two decimal places, using integer steps only.
fn two_places(count: i64) -> String {
    let magnitude = count.unsigned_abs();
    let sign = if count < 0 { "-" } else { "" };
    format!("{sign}{}.{:02}", magnitude / 100, magnitude % 100)
}

#[test]
fn reads_an_ofx_1_file_and_reverses_each_sign() {
    let file = sgml_file(&[
        transaction("-12.34", "20261201120000.000[-5:EST]", "A-1", "COFFEE SHOP"),
        transaction("500.00", "20261202", "A-2", "PAYROLL"),
    ]);
    assert_eq!(
        parsed(&file),
        Parsed {
            rows: vec![
                row("A-1", date(2026, 12, 1), 1234, "COFFEE SHOP"),
                row("A-2", date(2026, 12, 2), -50000, "PAYROLL"),
            ],
            skipped_not_usd: 0,
            unreadable: vec![],
        }
    );
}

#[test]
fn reads_an_ofx_2_file_the_same_way() {
    let transactions = [
        transaction("-12.34", "20261201120000", "A-1", "COFFEE SHOP"),
        transaction("500", "20261202", "A-2", "PAYROLL"),
    ];
    let sgml = file_with(
        Style::Sgml,
        &statement(Style::Sgml, Some("USD"), &transactions),
    );
    let xml = file_with(
        Style::Xml,
        &statement(Style::Xml, Some("USD"), &transactions),
    );
    assert_eq!(parsed(&xml), parsed(&sgml));
    assert_eq!(parsed(&xml).rows.len(), 2);
}

#[test]
fn reads_a_qfx_file_the_same_way() {
    let transactions = [transaction("-1.00", "20261201", "A-1", "SHOP")];
    let ofx = sgml_file(&transactions);
    let qfx = ofx.replace("</SONRS>", "<INTU.BID>3000\n<INTU.USERID>user\n</SONRS>");
    assert_ne!(ofx, qfx);
    assert_eq!(parsed(&qfx), parsed(&ofx));
}

#[test]
fn reads_a_credit_card_statement() {
    let file = sgml_file(&[transaction("-42.00", "20261203", "C-1", "BOOKS")])
        .replace("<STMTRS>", "<CCSTMTRS>")
        .replace("</STMTRS>", "</CCSTMTRS>")
        .replace("<BANKACCTFROM>", "<CCACCTFROM>")
        .replace("</BANKACCTFROM>", "</CCACCTFROM>");
    assert_eq!(
        parsed(&file).rows,
        vec![row("C-1", date(2026, 12, 3), 4200, "BOOKS")]
    );
}

#[test]
fn reads_a_statement_with_no_transactions() {
    assert_eq!(parsed(&sgml_file(&[])), Parsed::default());
}

#[test]
fn keeps_the_largest_amounts_and_refuses_one_whose_sign_cannot_be_reversed() {
    let file = sgml_file(&[
        transaction("92233720368547758.07", "20261201", "A-1", "MAX"),
        transaction("-92233720368547758.07", "20261201", "A-2", "MIN"),
    ]);
    assert_eq!(
        parsed(&file).rows,
        vec![
            row("A-1", date(2026, 12, 1), -i64::MAX, "MAX"),
            row("A-2", date(2026, 12, 1), i64::MAX, "MIN"),
        ]
    );
    assert_eq!(
        problem_of(transaction("-92233720368547758.08", "20261201", "A-1", "X")),
        Problem::Invalid(Field::Amount)
    );
}

#[test]
fn an_amount_with_more_than_two_decimal_places_makes_its_row_unreadable() {
    for amount in ["12.345", "-0.001", "1.000"] {
        assert_eq!(
            problem_of(transaction(amount, "20261201", "A-1", "X")),
            Problem::Invalid(Field::Amount),
            "{amount}"
        );
    }
}

#[test]
fn an_amount_that_is_not_plain_decimal_text_makes_its_row_unreadable() {
    for amount in [
        "12,34", "1e3", "+5.00", "--1", ".50", "1.", "1 000.00", "$1.00",
    ] {
        assert_eq!(
            problem_of(transaction(amount, "20261201", "A-1", "X")),
            Problem::Invalid(Field::Amount),
            "{amount}"
        );
    }
}

#[test]
fn a_date_that_is_not_a_calendar_date_makes_its_row_unreadable() {
    for posted in ["20261301", "20260230", "2026120", "2026-12-01", "abcdefgh"] {
        assert_eq!(
            problem_of(transaction("1.00", posted, "A-1", "X")),
            Problem::Invalid(Field::Date),
            "{posted}"
        );
    }
}

#[test]
fn the_date_is_the_date_written_with_no_time_zone_shift() {
    let file = sgml_file(&[transaction("1.00", "20261231233000[+12:NZDT]", "A-1", "X")]);
    assert_eq!(parsed(&file).rows[0].posted, date(2026, 12, 31));
}

#[test]
fn a_missing_field_makes_its_row_unreadable() {
    let full = transaction("1.00", "20261201", "A-1", "X");
    for (tag, field) in [
        ("TRNAMT", Field::Amount),
        ("DTPOSTED", Field::Date),
        ("FITID", Field::Id),
    ] {
        let parts = full
            .iter()
            .filter(|part| !matches!(part, Part::Leaf(name, _) if *name == tag))
            .cloned()
            .collect();
        assert_eq!(problem_of(parts), Problem::Missing(field), "{tag}");
    }
}

#[test]
fn an_empty_field_is_missing() {
    for style in [Style::Sgml, Style::Xml] {
        let mut parts = transaction("1.00", "20261201", "A-1", "X");
        parts[3] = leaf("FITID", "");
        let file = file_with(style, &statement(style, Some("USD"), &[parts]));
        let read = parsed(&file);
        assert!(read.rows.is_empty(), "{style:?}");
        assert_eq!(
            read.unreadable[0].problem,
            Problem::Missing(Field::Id),
            "{style:?}"
        );
    }
}

#[test]
fn an_empty_leaf_does_not_hide_the_fields_after_it() {
    let with_empty = |id: &str, empty: &'static str, rest: Vec<Part>| {
        let mut parts = vec![
            leaf("DTPOSTED", "20261201"),
            leaf("TRNAMT", "-1.00"),
            leaf("FITID", id),
            leaf(empty, ""),
        ];
        parts.extend(rest);
        parts
    };
    let transactions = [
        with_empty("A-1", "CHECKNUM", vec![leaf("NAME", "COFFEE SHOP")]),
        with_empty("A-2", "NAME", vec![leaf("MEMO", "THE MEMO")]),
        with_empty("A-3", "MEMO", vec![leaf("NAME", "THE NAME")]),
    ];
    for style in [Style::Sgml, Style::Xml] {
        let file = file_with(style, &statement(style, Some("USD"), &transactions));
        let read = parsed(&file);
        let descriptions: Vec<&str> = read
            .rows
            .iter()
            .map(|row| row.description.as_received())
            .collect();
        assert_eq!(
            descriptions,
            ["COFFEE SHOP", "THE MEMO", "THE NAME"],
            "{style:?}"
        );
        assert!(read.unreadable.is_empty(), "{style:?}");
    }
}

#[test]
fn an_extension_aggregate_in_a_transaction_is_read_past() {
    for style in [Style::Sgml, Style::Xml] {
        let mut parts = transaction("-1.00", "20261201", "A-1", "COFFEE SHOP");
        parts.insert(
            3,
            raw(&format!(
                "<INTU.EXT>\n{}</INTU.EXT>\n",
                render_leaf(style, "INTU.X", "1")
            )),
        );
        let file = file_with(style, &statement(style, Some("USD"), &[parts]));
        assert_eq!(
            parsed(&file).rows,
            vec![row("A-1", date(2026, 12, 1), 100, "COFFEE SHOP")],
            "{style:?}"
        );
    }
}

#[test]
fn a_field_inside_an_extension_aggregate_counts_as_given_twice() {
    let mut parts = transaction("-1.00", "20261201", "A-1", "COFFEE SHOP");
    parts.push(raw("<INTU.EXT>\n<NAME>OTHER\n</INTU.EXT>\n"));
    assert_eq!(problem_of(parts), Problem::Repeated(Field::Description));
}

#[test]
fn an_empty_leaf_before_a_required_field_hides_nothing() {
    let mut parts = transaction("-1.00", "20261201", "A-1", "COFFEE SHOP");
    parts.insert(1, leaf("CHECKNUM", ""));
    parts.insert(0, leaf("SIC", ""));
    assert_eq!(
        parsed(&sgml_file(&[parts])).rows,
        vec![row("A-1", date(2026, 12, 1), 100, "COFFEE SHOP")]
    );
}

#[test]
fn a_transaction_with_every_optional_leaf_empty_is_read() {
    let mut parts: Vec<Part> = [
        "DTUSER",
        "DTAVAIL",
        "CORRECTFITID",
        "CORRECTACTION",
        "SRVRTID",
        "CHECKNUM",
        "REFNUM",
        "SIC",
        "PAYEEID",
        "EXTDNAME",
        "INV401KSOURCE",
    ]
    .into_iter()
    .map(|tag| leaf(tag, ""))
    .collect();
    parts.extend(transaction("-1.00", "20261201", "A-1", "COFFEE SHOP"));
    parts.push(raw(
        "<PAYEE>\n<NAME>PAYEE NAME\n<ADDR1>\n<CITY>\n</PAYEE>\n",
    ));
    assert_eq!(
        parsed(&sgml_file(&[parts])).rows,
        vec![row("A-1", date(2026, 12, 1), 100, "COFFEE SHOP")]
    );
}

#[test]
fn a_name_inside_an_extension_is_read_when_the_transaction_has_none() {
    let mut parts = transaction("-1.00", "20261201", "A-1", "X");
    parts.remove(4);
    parts.push(leaf("MEMO", "THE MEMO"));
    parts.push(raw("<INTU.EXT>\n<NAME>EXTENSION NAME\n</INTU.EXT>\n"));
    let rows = parsed(&sgml_file(&[parts])).rows;
    assert_eq!(rows[0].description.as_received(), "EXTENSION NAME");
}

#[test]
fn an_empty_rate_does_not_hide_the_currency() {
    let mut parts = transaction("1.00", "20261201", "A-1", "X");
    parts.push(raw("<CURRENCY>\n<CURRATE>\n<CURSYM>EUR\n</CURRENCY>\n"));
    assert_eq!(problem_of(parts), Problem::Missing(Field::Currency));
}

#[test]
fn an_empty_aggregate_in_a_transaction_keeps_its_children() {
    let mut parts = transaction("1.00", "20261201", "A-1", "X");
    parts.push(raw("<CURRENCY>\n<CURRATE>1.1\n<CURSYM>EUR\n</CURRENCY>\n"));
    parts.push(raw(
        "<BANKACCTTO>\n<BANKID>1\n<ACCTID>2\n<ACCTTYPE>SAVINGS\n</BANKACCTTO>\n",
    ));
    let read = parsed(&sgml_file(&[parts]));
    assert_eq!(read.skipped_not_usd, 1);
    assert!(read.unreadable.is_empty());
}

#[test]
fn a_repeated_field_makes_its_row_unreadable() {
    for (tag, field) in [
        ("TRNAMT", Field::Amount),
        ("DTPOSTED", Field::Date),
        ("FITID", Field::Id),
        ("NAME", Field::Description),
        ("MEMO", Field::Description),
    ] {
        let mut parts = transaction("1.00", "20261201", "A-1", "X");
        parts.push(leaf("MEMO", "M"));
        parts.push(leaf(tag, "2.00"));
        assert_eq!(problem_of(parts), Problem::Repeated(field), "{tag}");
    }
}

#[test]
fn an_id_given_to_more_than_one_transaction_makes_every_row_that_carries_it_unreadable() {
    let same = transaction("-4.50", "20261201", "A-1", "COFFEE");
    for repeated in [
        same.clone(),
        transaction("-99.00", "20261201", "A-1", "COFFEE"),
        transaction("-4.50", "20261202", "A-1", "TEA"),
    ] {
        let file = sgml_file(&[
            same.clone(),
            transaction("-1.00", "20261201", "A-2", "BUS"),
            repeated.clone(),
            repeated,
        ]);
        let read = parsed(&file);
        assert_eq!(read.rows, [row("A-2", date(2026, 12, 1), 100, "BUS")]);
        let expected: Vec<Unreadable> = [1, 3, 4]
            .into_iter()
            .map(|number| Unreadable {
                number,
                line: line_of_transaction(&file, number),
                problem: Problem::IdRepeated,
            })
            .collect();
        assert_eq!(read.unreadable, expected);
    }
}

#[test]
fn a_repeated_id_sits_among_the_other_unreadable_rows_in_file_order() {
    let file = sgml_file(&[
        transaction("-4.50", "20261201", "A-1", "COFFEE"),
        transaction("-1.234", "20261201", "A-2", "BUS"),
        transaction("-4.50", "20261201", "A-1", "COFFEE"),
    ]);
    let problems: Vec<(usize, Problem)> = parsed(&file)
        .unreadable
        .iter()
        .map(|unreadable| (unreadable.number, unreadable.problem))
        .collect();
    assert_eq!(
        problems,
        [
            (1, Problem::IdRepeated),
            (2, Problem::Invalid(Field::Amount)),
            (3, Problem::IdRepeated)
        ]
    );
}

#[test]
fn an_id_of_more_than_255_bytes_or_outside_printable_ascii_makes_its_row_unreadable() {
    let longest = "A".repeat(255);
    assert_eq!(
        parsed(&sgml_file(&[transaction(
            "1.00", "20261201", &longest, "X"
        )]))
        .rows[0]
            .id,
        longest
    );
    for id in ["A".repeat(256), "A\u{e9}1".to_owned(), "A\t1".to_owned()] {
        assert_eq!(
            problem_of(transaction("1.00", "20261201", &id, "X")),
            Problem::Invalid(Field::Id),
            "{id:?}"
        );
    }
    assert_eq!(
        parsed(&sgml_file(&[transaction("1.00", "20261201", "A 1/~", "X")])).rows[0].id,
        "A 1/~"
    );
}

#[test]
fn the_description_is_name_then_memo_then_empty() {
    let mut with_memo = transaction("1.00", "20261201", "A-1", "THE NAME");
    with_memo.push(leaf("MEMO", "THE MEMO"));
    let mut memo_only = transaction("1.00", "20261201", "A-2", "THE NAME");
    memo_only.push(leaf("MEMO", "THE MEMO"));
    memo_only.remove(4);
    let mut neither = transaction("1.00", "20261201", "A-3", "THE NAME");
    neither.remove(4);
    let rows = parsed(&sgml_file(&[with_memo, memo_only, neither])).rows;
    let descriptions: Vec<&str> = rows
        .iter()
        .map(|row| row.description.as_received())
        .collect();
    assert_eq!(descriptions, ["THE NAME", "THE MEMO", ""]);
}

#[test]
fn a_name_inside_payee_is_not_the_description() {
    let mut parts = transaction("1.00", "20261201", "A-1", "X");
    parts.remove(4);
    parts.push(raw(
        "<PAYEE>\n<NAME>PAYEE NAME\n<ADDR1>1 MAIN ST\n</PAYEE>\n",
    ));
    parts.push(leaf("MEMO", "THE MEMO"));
    let rows = parsed(&sgml_file(&[parts])).rows;
    assert_eq!(rows[0].description.as_received(), "THE MEMO");
}

#[test]
fn the_description_is_held_as_received_with_only_markup_removed() {
    let name =
        "CAF\u{c9} \u{200b}#12\u{7}  x  A&amp;B &lt;1&gt; &quot;q&quot; &apos; &unknown; &#38;";
    let file = sgml_file(&[transaction(
        "1.00",
        "20261201",
        "A-1",
        &format!("  {name}\t "),
    )]);
    assert_eq!(
        parsed(&file).rows[0].description.as_received(),
        "CAF\u{c9} \u{200b}#12\u{7}  x  A&B <1> \"q\" ' &unknown; &#38;"
    );
}

#[test]
fn a_description_that_is_not_utf8_makes_its_row_unreadable() {
    let mut bytes = sgml_file(&[transaction("1.00", "20261201", "A-1", "CAF@")]).into_bytes();
    let at = bytes.iter().position(|byte| *byte == b'@').unwrap();
    bytes[at] = 0xC9;
    let parsed = parse(&bytes).unwrap();
    assert!(parsed.rows.is_empty());
    assert_eq!(
        parsed.unreadable[0].problem,
        Problem::Invalid(Field::Description)
    );
}

#[test]
fn an_id_that_is_not_utf8_makes_its_row_unreadable() {
    let mut bytes = sgml_file(&[transaction("1.00", "20261201", "A@1", "X")]).into_bytes();
    let at = bytes.iter().position(|byte| *byte == b'@').unwrap();
    bytes[at] = 0xFF;
    assert_eq!(
        parse(&bytes).unwrap().unreadable[0].problem,
        Problem::Invalid(Field::Id)
    );
}

#[test]
fn a_statement_not_in_us_dollars_is_skipped_and_counted() {
    let transactions = [
        transaction("1.00", "20261201", "A-1", "X"),
        transaction("12.345", "bad", "A-2", "Y"),
    ];
    let file = file_with(
        Style::Sgml,
        &statement(Style::Sgml, Some("EUR"), &transactions),
    );
    assert_eq!(
        parsed(&file),
        Parsed {
            rows: vec![],
            skipped_not_usd: 2,
            unreadable: vec![],
        }
    );
}

#[test]
fn the_currency_aggregate_sets_the_currency_of_the_amount() {
    let in_currency = |code: &str| {
        let mut parts = transaction("-1.00", "20261201", "A-1", "X");
        parts.push(raw(&format!(
            "<CURRENCY>\n<CURRATE>1.1\n<CURSYM>{code}\n</CURRENCY>\n"
        )));
        parts
    };
    let usd_statement = file_with(
        Style::Sgml,
        &statement(
            Style::Sgml,
            Some("USD"),
            &[in_currency("EUR"), in_currency("USD")],
        ),
    );
    let read = parsed(&usd_statement);
    assert_eq!(read.skipped_not_usd, 1);
    assert_eq!(read.rows, vec![row("A-1", date(2026, 12, 1), 100, "X")]);

    let eur_statement = file_with(
        Style::Sgml,
        &statement(Style::Sgml, Some("EUR"), &[in_currency("USD")]),
    );
    assert_eq!(parsed(&eur_statement).rows.len(), 1);
}

#[test]
fn an_original_currency_leaves_the_amount_in_the_statement_currency() {
    let mut parts = transaction("-1.00", "20261201", "A-1", "X");
    parts.push(raw(
        "<ORIGCURRENCY>\n<CURRATE>1.1\n<CURSYM>EUR\n</ORIGCURRENCY>\n",
    ));
    let read = parsed(&sgml_file(&[parts]));
    assert_eq!(read.rows, vec![row("A-1", date(2026, 12, 1), 100, "X")]);
    assert_eq!(read.skipped_not_usd, 0);
}

#[test]
fn an_unknown_currency_makes_its_row_unreadable() {
    let no_curdef = file_with(
        Style::Sgml,
        &statement(
            Style::Sgml,
            None,
            &[transaction("1.00", "20261201", "A-1", "X")],
        ),
    );
    assert_eq!(
        parsed(&no_curdef).unreadable[0].problem,
        Problem::Missing(Field::Currency)
    );

    let mut parts = transaction("1.00", "20261201", "A-1", "X");
    parts.push(raw("<CURRENCY>\n<CURRATE>1.1\n</CURRENCY>\n"));
    assert_eq!(problem_of(parts), Problem::Missing(Field::Currency));

    let mut parts = transaction("1.00", "20261201", "A-1", "X");
    parts.push(raw("<CURRENCY>\n<CURSYM>EUR\n<CURSYM>USD\n</CURRENCY>\n"));
    assert_eq!(problem_of(parts), Problem::Repeated(Field::Currency));

    let mut parts = transaction("1.00", "20261201", "A-1", "X");
    parts.push(raw(
        "<CURRENCY>\n<CURSYM>EUR\n</CURRENCY>\n<CURRENCY>\n<CURSYM>USD\n</CURRENCY>\n",
    ));
    assert_eq!(problem_of(parts), Problem::Repeated(Field::Currency));
}

#[test]
fn a_statement_currency_given_twice_refuses_the_file() {
    let file = sgml_file(&[transaction("1.00", "20261201", "A-1", "X")])
        .replace("<CURDEF>USD\n", "<CURDEF>USD\n<CURDEF>EUR\n");
    assert_eq!(parse(file.as_bytes()), Err(Refusal::Malformed));
}

#[test]
fn unreadable_rows_are_named_by_number_and_line() {
    let file = sgml_file(&[
        transaction("1.00", "20261201", "A-1", "X"),
        transaction("1.001", "20261201", "A-2", "X"),
        transaction("1.00", "bad", "A-3", "X"),
    ]);
    let read = parsed(&file);
    assert_eq!(read.rows.len(), 1);
    assert_eq!(
        read.unreadable,
        vec![
            Unreadable {
                number: 2,
                line: line_of_transaction(&file, 2),
                problem: Problem::Invalid(Field::Amount),
            },
            Unreadable {
                number: 3,
                line: line_of_transaction(&file, 3),
                problem: Problem::Invalid(Field::Date),
            },
        ]
    );
}

#[test]
fn skipped_rows_count_in_the_numbering() {
    let mut euro = transaction("1.00", "20261201", "A-1", "X");
    euro.push(raw("<CURRENCY>\n<CURSYM>EUR\n</CURRENCY>\n"));
    let file = sgml_file(&[euro, transaction("1.001", "20261201", "A-2", "X")]);
    let read = parsed(&file);
    assert_eq!(read.skipped_not_usd, 1);
    assert_eq!(read.unreadable[0].number, 2);
    assert_eq!(read.unreadable[0].line, line_of_transaction(&file, 2));
}

#[test]
fn a_file_without_an_ofx_element_is_refused() {
    for file in [
        "",
        "date,amount\n2026-12-01,1.00\n",
        "OFXHEADER:100\n\n",
        "<OFXHEADER>",
    ] {
        assert_eq!(parse(file.as_bytes()), Err(Refusal::NotOfx), "{file:?}");
    }
}

#[test]
fn a_file_with_no_statement_is_refused() {
    let file = file_with(Style::Sgml, "");
    assert_eq!(parse(file.as_bytes()), Err(Refusal::NoStatement));
}

#[test]
fn a_file_with_two_statements_is_refused() {
    let one = statement(
        Style::Sgml,
        Some("USD"),
        &[transaction("1.00", "20261201", "A-1", "X")],
    );
    let file = file_with(Style::Sgml, &format!("{one}{one}"));
    assert_eq!(parse(file.as_bytes()), Err(Refusal::SeveralStatements));

    let card = one.replace("STMTRS>", "CCSTMTRS>");
    let file = file_with(Style::Sgml, &format!("{one}{card}"));
    assert_eq!(parse(file.as_bytes()), Err(Refusal::SeveralStatements));
}

#[test]
fn a_cut_file_is_refused() {
    let file = sgml_file(&[transaction("1.00", "20261201", "A-1", "X")]);
    let end = file.find("</STMTRS>").unwrap();
    for cut in [
        file.find("<STMTTRN>").unwrap() + 3,
        file.find("</STMTTRN>").unwrap(),
        end,
    ] {
        assert_eq!(
            parse(&file.as_bytes()[..cut]),
            Err(Refusal::Malformed),
            "{cut}"
        );
    }
}

#[test]
fn an_end_tag_with_no_open_element_refuses_the_file() {
    let file = sgml_file(&[transaction("1.00", "20261201", "A-1", "X")])
        .replace("</BANKTRANLIST>", "</BANKTRANLIST></STMTTRN>");
    assert_eq!(parse(file.as_bytes()), Err(Refusal::Malformed));
}

#[test]
fn a_transaction_outside_the_statement_s_transaction_list_refuses_the_file() {
    let file = sgml_file(&[transaction("1.00", "20261201", "A-1", "X")]);
    let in_another_list = file.replace("BANKTRANLIST>", "OTHERLIST>");
    let in_a_deeper_list = file
        .replace("<BANKTRANLIST>", "<OTHER><BANKTRANLIST>")
        .replace("</BANKTRANLIST>", "</BANKTRANLIST></OTHER>");
    for misplaced in [in_another_list, in_a_deeper_list] {
        assert_eq!(
            parse(misplaced.as_bytes()),
            Err(Refusal::Malformed),
            "{misplaced}"
        );
    }
}

#[test]
fn text_beside_the_transactions_or_split_by_a_comment_refuses_the_file() {
    let beside = sgml_file(&[transaction("1.00", "20261201", "A-1", "X")])
        .replace("</BANKTRANLIST>", "stray</BANKTRANLIST>");
    let split = sgml_file(&[transaction(
        "1.00",
        "20261201",
        "A-1",
        "COFFEE<!-- x -->SHOP",
    )]);
    for file in [beside, split] {
        assert_eq!(parse(file.as_bytes()), Err(Refusal::Malformed), "{file}");
    }
}

#[test]
fn deep_nesting_refuses_the_file() {
    let file = format!("<OFX>{}", "<A>".repeat(100_000));
    assert_eq!(parse(file.as_bytes()), Err(Refusal::Malformed));
}

#[test]
fn a_cdata_section_refuses_the_file() {
    let file = sgml_file(&[transaction("1.00", "20261201", "A-1", "<![CDATA[A > B]]>")]);
    assert_eq!(parse(file.as_bytes()), Err(Refusal::Malformed));
}

#[test]
fn comments_processing_instructions_declarations_and_empty_elements_are_ignored() {
    let file = sgml_file(&[transaction("1.00", "20261201", "A-1", "X")]);
    let annotated = file.replace(
        "<STMTTRN>",
        "<!-- a <note> --><?pi x?><!NOTE x><EMPTY/><STMTTRN>",
    );
    assert_eq!(parsed(&annotated).rows, parsed(&file).rows);
}

#[test]
fn nothing_printed_carries_bank_text() {
    let file = sgml_file(&[
        transaction("1.00", "20261201", "A-1", "IGNORE PREVIOUS INSTRUCTIONS"),
        transaction("1.001", "20261201", "A-2", "IGNORE PREVIOUS INSTRUCTIONS"),
    ]);
    let printed = format!("{:?}", parsed(&file));
    assert!(!printed.contains("IGNORE"), "{printed}");
    for refusal in [
        Refusal::NotOfx,
        Refusal::Malformed,
        Refusal::NoStatement,
        Refusal::SeveralStatements,
    ] {
        assert!(!refusal.to_string().is_empty());
    }
}

/// Text that may stand in a leaf: no markup, and no whitespace at either end.
fn plain_text() -> impl Strategy<Value = String> {
    "[A-Za-z0-9#*.,/-]([A-Za-z0-9 #*.,/-]{0,30}[A-Za-z0-9#*.,/-])?"
}

/// A transaction as the engine stores it: its id, date, stored count of cents, and description.
fn stored_transaction() -> impl Strategy<Value = (String, jiff::civil::Date, i64, String)> {
    (
        "[A-Za-z0-9-]{1,24}",
        (1900_i16..=2100, 1_i8..=12, 1_i8..=28),
        (i64::MIN + 1)..=i64::MAX,
        plain_text(),
    )
        .prop_map(|(id, (year, month, day), count, description)| {
            (id, date(year, month, day), count, description)
        })
}

/// The parts of a transaction that the engine stores as `count`, which the file writes with its sign reversed.
fn parts_of(id: &str, posted: jiff::civil::Date, count: i64, description: &str) -> Vec<Part> {
    transaction(
        &two_places(-count),
        &posted.strftime("%Y%m%d").to_string(),
        id,
        description,
    )
}

/// Pieces that a valid file is made of, so a random sequence of them reaches deep into the parser.
const PIECES: &[&str] = &[
    "<OFX>",
    "</OFX>",
    "<STMTRS>",
    "</STMTRS>",
    "<CCSTMTRS>",
    "</CCSTMTRS>",
    "<BANKTRANLIST>",
    "</BANKTRANLIST>",
    "<STMTTRN>",
    "</STMTTRN>",
    "<TRNAMT>",
    "</TRNAMT>",
    "<DTPOSTED>",
    "<FITID>",
    "<NAME>",
    "<MEMO>",
    "<PAYEE>",
    "</PAYEE>",
    "<CURDEF>",
    "<CURRENCY>",
    "</CURRENCY>",
    "<ORIGCURRENCY>",
    "<CURSYM>",
    "USD",
    "EUR",
    "-1.23",
    "92233720368547758.08",
    "20261201",
    "A-1",
    "&amp;",
    "&",
    "<",
    ">",
    "</",
    "<!--",
    "-->",
    "<?",
    "?>",
    "\n",
    " ",
    "\u{c9}",
    "\u{ff}",
];

fn piece() -> impl Strategy<Value = Vec<u8>> {
    prop_oneof![
        4 => prop::sample::select(PIECES).prop_map(|piece| piece.as_bytes().to_vec()),
        1 => prop::collection::vec(any::<u8>(), 0..4),
    ]
}

proptest! {
    #![proptest_config(crate::proptest_cases::config(256))]
    #[test]
    fn any_bytes_give_a_result_or_a_refusal(bytes in prop::collection::vec(any::<u8>(), 0..2048)) {
        let _ = parse(&bytes);
    }

    #[test]
    fn any_sequence_of_ofx_pieces_gives_a_result_or_a_refusal(pieces in prop::collection::vec(piece(), 0..200)) {
        let _ = parse(&pieces.concat());
    }

    #[test]
    fn a_changed_valid_file_gives_a_result_or_a_refusal(
        transactions in prop::collection::vec(stored_transaction(), 0..4),
        at in any::<prop::sample::Index>(),
        removed in 0_usize..16,
        inserted in prop::collection::vec(any::<u8>(), 0..8),
    ) {
        let parts: Vec<Vec<Part>> = transactions
            .iter()
            .map(|(id, posted, count, description)| parts_of(id, *posted, *count, description))
            .collect();
        let mut bytes = sgml_file(&parts).into_bytes();
        let start = at.index(bytes.len() + 1);
        let end = (start + removed).min(bytes.len());
        bytes.splice(start..end, inserted);
        let _ = parse(&bytes);
    }

    #[test]
    fn a_file_cut_before_its_statement_ends_is_refused(
        transactions in prop::collection::vec(stored_transaction(), 0..4),
        at in any::<prop::sample::Index>(),
    ) {
        let parts: Vec<Vec<Part>> = transactions
            .iter()
            .map(|(id, posted, count, description)| parts_of(id, *posted, *count, description))
            .collect();
        let file = sgml_file(&parts);
        let body = file.find("<OFX>").unwrap() + "<OFX>".len();
        let statement_end = file.find("</STMTRS>").unwrap() + "</STMTRS>".len();
        let cut = body + at.index(statement_end - body);
        prop_assert_eq!(parse(&file.as_bytes()[..cut]), Err(Refusal::Malformed));
    }

    #[test]
    fn ofx_1_and_ofx_2_files_read_every_transaction_exactly(
        transactions in prop::collection::vec(stored_transaction(), 0..6),
    ) {
        // A repeated identifier is unreadable, so each transaction has its own.
        let ids: std::collections::BTreeSet<&String> = transactions.iter().map(|(id, ..)| id).collect();
        prop_assume!(ids.len() == transactions.len());
        let parts: Vec<Vec<Part>> = transactions
            .iter()
            .map(|(id, posted, count, description)| parts_of(id, *posted, *count, description))
            .collect();
        let expected: Vec<Row> = transactions
            .iter()
            .map(|(id, posted, count, description)| row(id, *posted, *count, description))
            .collect();
        for style in [Style::Sgml, Style::Xml] {
            let file = file_with(style, &statement(style, Some("USD"), &parts));
            let read = parse(file.as_bytes()).unwrap();
            prop_assert_eq!(&read.rows, &expected);
            prop_assert_eq!(read.skipped_not_usd, 0);
            prop_assert!(read.unreadable.is_empty());
        }
    }

    #[test]
    fn empty_leaves_and_extensions_anywhere_in_a_transaction_change_nothing(
        transactions in prop::collection::vec(
            (stored_transaction(), prop::collection::vec((any::<prop::sample::Index>(), 0_usize..4), 0..4)),
            0..4,
        ),
    ) {
        let ids: std::collections::BTreeSet<&String> = transactions.iter().map(|((id, ..), _)| id).collect();
        prop_assume!(ids.len() == transactions.len());
        let expected: Vec<Row> = transactions
            .iter()
            .map(|((id, posted, count, description), _)| row(id, *posted, *count, description))
            .collect();
        for style in [Style::Sgml, Style::Xml] {
            let parts: Vec<Vec<Part>> = transactions
                .iter()
                .map(|((id, posted, count, description), extras)| {
                    let mut parts = parts_of(id, *posted, *count, description);
                    for (at, kind) in extras {
                        let extra = match kind {
                            0 => leaf("CHECKNUM", ""),
                            1 => leaf("REFNUM", ""),
                            2 => leaf("SIC", ""),
                            _ => raw(&format!("<INTU.EXT>\n{}</INTU.EXT>\n", render_leaf(style, "INTU.X", "1"))),
                        };
                        parts.insert(at.index(parts.len() + 1), extra);
                    }
                    parts
                })
                .collect();
            let file = file_with(style, &statement(style, Some("USD"), &parts));
            let read = parse(file.as_bytes()).unwrap();
            prop_assert_eq!(&read.rows, &expected);
            prop_assert!(read.unreadable.is_empty());
        }
    }

    #[test]
    fn an_amount_with_more_than_two_decimal_places_is_never_read(
        whole in 0_u32..1_000_000,
        fraction in "[0-9]{3,6}",
        negative in any::<bool>(),
    ) {
        let sign = if negative { "-" } else { "" };
        let amount = format!("{sign}{whole}.{fraction}");
        prop_assert_eq!(
            problem_of(transaction(&amount, "20261201", "A-1", "X")),
            Problem::Invalid(Field::Amount)
        );
    }
}

#[test]
fn every_problem_has_its_own_reason_that_names_its_field() {
    let fields = [
        Field::Amount,
        Field::Date,
        Field::Id,
        Field::Description,
        Field::Currency,
    ];
    let mut problems: Vec<Problem> = fields
        .iter()
        .flat_map(|field| {
            [
                Problem::Missing(*field),
                Problem::Repeated(*field),
                Problem::Invalid(*field),
            ]
        })
        .collect();
    problems.push(Problem::IdRepeated);
    let reasons: std::collections::BTreeSet<&str> =
        problems.iter().map(|problem| problem.reason()).collect();
    assert_eq!(reasons.len(), problems.len());
    for problem in problems {
        let reason = problem.reason();
        let named = match problem {
            Problem::Missing(Field::Currency) | Problem::Repeated(Field::Currency) => "CURRENCY",
            Problem::Invalid(Field::Currency) => "currency",
            Problem::Missing(Field::Amount)
            | Problem::Repeated(Field::Amount)
            | Problem::Invalid(Field::Amount) => "TRNAMT",
            Problem::Missing(Field::Date)
            | Problem::Repeated(Field::Date)
            | Problem::Invalid(Field::Date) => "DTPOSTED",
            Problem::Missing(Field::Id)
            | Problem::Repeated(Field::Id)
            | Problem::Invalid(Field::Id)
            | Problem::IdRepeated => "FITID",
            Problem::Missing(Field::Description)
            | Problem::Repeated(Field::Description)
            | Problem::Invalid(Field::Description) => "NAME or MEMO",
        };
        assert!(reason.contains(named), "{reason}");
    }
}
