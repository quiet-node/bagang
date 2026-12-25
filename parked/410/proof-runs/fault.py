"""Plants one fault: a provider sync stops counting one purchase and leaves every link."""
p = "src/storage/sync.rs"
s = open(p).read()
old = "                |tx| keep(tx, connection, &provider_item, &from, &changes, now),\n            );\n            let _ = reply.send(written.map(|(batch, applied)| Applied { batch, ..applied }));"
assert s.count(old) == 1
new = '''                |tx| {
                    tx.execute(
                        "UPDATE transactions SET duplicate_of_id = (SELECT min(id) FROM counted_transactions)
                         WHERE id = (SELECT max(id) FROM counted_transactions) AND (SELECT count(*) FROM counted_transactions) > 1",
                        [],
                    )?;
                    keep(tx, connection, &provider_item, &from, &changes, now)
                },
            );
            let _ = reply.send(written.map(|(batch, applied)| Applied { batch, ..applied }));'''
s = s.replace(old, new)
open(p, "w").write(s)
print("PLANTED")
