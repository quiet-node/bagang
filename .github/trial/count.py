"""Makes the property step of a correction say what it met, one line per correction. For the trial only."""
path = "src/storage/imports/tests.rs"
text = open(path).read()
for old, new in (
    ("                match answer {\n                    Ok((batch, corrected)) => {\n",
     '                let kind = match &answer { Ok((None, _)) => "unchanged", Ok(_) if to.is_none() => "new", Ok(_) => "back", Err(_) => "refused" };\n'
     '                println!("CORRECTION {kind} feeds {} newest {} live {} imports {} step {done}", feeds.len(), number == current, connection == bank.connection, imports.len());\n'),
):
    assert text.count(old) == 1, old
    text = text.replace(old, new + old)
open(path, "w").write(text)
