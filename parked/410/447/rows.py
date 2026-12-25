"""Adds the rows after every step to the message of a failed comparison of the categories. Changes no check."""
p = "src/storage/imports/tests.rs"
s = open(p).read()


def put(old, new):
    global s
    assert s.count(old) == 1, (s.count(old), old)
    s = s.replace(old, new)


cat = open("/tmp/r3/cat.rs").read()
start = cat.index("fn probe_state(")
body = cat[start:cat.index("\n}\n", start) + 3]
body = body.replace("fn probe_state(conn: &rusqlite::Connection) {", "fn rows_now(conn: &rusqlite::Connection) -> String {")
body = body.replace("    if !PRINT.get() {\n        return;\n    }\n", "")
body = body.replace('    println!("PROBE  {line}");\n', "    line\n")
assert "PRINT" not in body and "PROBE" not in body
s += "\n" + body
put("    for (done, step) in steps.into_iter().enumerate() {\n        // Each update has its own time",
    "    let mut rows_after = String::new();\n    for (done, step) in steps.into_iter().enumerate() {\n        let named = format!(\"{step:?}\");\n        // Each update has its own time")
put("""        if only_moves {
            check_kept_categories(
                (&counted_before, &categories_before),
                (&counted_after, &categories_after),
            )?;
        }
""", """        rows_after.push_str(&format!(" ## {done} {named}: {}", rows_now(&conn)));
        if only_moves {
            check_kept_categories(
                (&counted_before, &categories_before),
                (&counted_after, &categories_after),
            )
            .map_err(|error| TestCaseError::fail(format!("{error} ROWS{rows_after} ROWSEND")))?;
        }
""")
open(p, "w").write(s)
