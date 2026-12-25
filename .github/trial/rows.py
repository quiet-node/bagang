"""Adds a test that plays one order of steps in several forms and prints every purchase with its category after each step. For the trial only."""
import sys

path = "src/storage/imports/tests.rs"
text = open(path).read()
anchor = "        // The counted copy holds the category: when a step"
assert text.count(anchor) == 1
text = text.replace(anchor, '''        if std::env::var("ORDER_ROWS").is_ok() {
            let mut statement = conn
                .prepare(
                    "SELECT format('purchase %d acc %d%s category %s set by %s, links %s', id, account_id,
                         iif(id IN (SELECT id FROM counted_transactions), ' COUNTED', ''),
                         coalesce(category_id, '-'), coalesce(category_set_by_batch_id, '-'),
                         (SELECT group_concat(format('%s %s%s', coalesce(provider_account, 'file ' || file_import_id), coalesce(source_identifier, '-'),
                                 iif(removed_at IS NULL, '', ' ended')), ' + ')
                          FROM transaction_links WHERE transaction_id = transactions.id))
                     FROM transactions ORDER BY id",
                )
                .unwrap();
            let rows = statement.query_map([], |row| row.get::<_, String>(0)).unwrap();
            println!("ROWS after step {done}");
            for row in rows {
                println!("ROWS     {}", row.unwrap());
            }
        }
''' + anchor)
corrections = "Step::CorrectAccount" in text
text += '''
#[test]
fn one_order_prints_its_rows() {
    let two = vec![(0, 1), (0, 1)];
    let one = vec![(0, 1)];
    let sent = |rows: &[(i64, u8)]| Step::Sync(rows.iter().map(|(amount, day)| (*amount, *day, false)).collect());
    let mut red = 0;
    for exclude in [Some(0), Some(1), None] {
        for chosen in 0..3 {
            for corrections in 0..=CORRECTIONS {
                let mut steps = vec![
                    Step::Import(two.clone()),
                    Step::Import(one.clone()),
                    sent(&two),
                    sent(&one),
                    Step::Classify(chosen, false),
                ];
                steps.extend(exclude.map(Step::Exclude));
                CORRECT
                println!("ORDER exclude {exclude:?} classify {chosen} corrections {corrections}");
                let ended = every_order(steps);
                red += usize::from(ended.is_err());
                println!("ORDER ended {:?}", ended.map_err(|error| error.to_string()));
            }
        }
    }
    println!("ORDERS red {red}");
}
'''.replace("0..=CORRECTIONS", "0..=2" if corrections else "0..=0").replace(
    "                CORRECT\n",
    "                steps.extend((0..corrections).map(|_| Step::CorrectAccount(0)));\n" if corrections else "")
open(path, "w").write(text)
