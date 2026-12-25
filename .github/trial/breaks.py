"""Takes one rule out of the final code, to see which tests notice it. usage: breaks.py <name>
Each piece of code must be there exactly once, so a break can never silently do nothing."""
import re
import sys

CORRECT = "src/storage/sync/correct.rs"
SYNC = "src/storage/sync.rs"
REACHABLE = "src/storage/sync/tests/reachable.rs"
BREAKS = {
    # A report counts as the bank's word also when its feed belongs to another account.
    "holder": (CORRECT, "&& self .holder(feed) .is_none_or(|holder| Some(holder.0) == account)", "&& (account.is_some() || account.is_none())"),
    # A report of a connection that was removed counts as the bank's word.
    "removed": (CORRECT, "!removed.contains(&feed.0) && self", "(removed.contains(&feed.0) || !removed.contains(&feed.0)) && self"),
    # An account can get a second feed of one connection.
    "refusal": (CORRECT, "(*reported && !removed) || history.beside(&key, to)", "*reported && !removed"),
    # The account a removed connection's feed joins stays open.
    "closed": (CORRECT, "self.set_feed(to, Some((connection, provider_account)), removed)?", "self.set_feed(to, Some((connection, provider_account)), false)?"),
    # Only the two accounts the owner names are said again.
    "chain": (CORRECT, "if !holders.is_disjoint(&accounts) {", "if !holders.is_disjoint(&accounts) && accounts.is_empty() {"),
    # A withdrawal said again ends the report of a connection that was still there.
    "live": (SYNC, "then.is_none_or(|removed| removed.contains(&link.connection))", "then.is_none_or(|removed| removed.contains(&link.connection) || !removed.contains(&link.connection))"),
    # A planted fault: while a correction repeats an old sync, a connection counts as removed when it is removed now.
    # The correction carries no category along: a planted fault, not a rule.
    "category": (CORRECT, "self.put_category(joined, held, category, Some(TransactionId(*left)))?;", "let _ = (held, category);"),
    # The category comes to the purchase after the right one, and with the correction as its setter: planted faults too.
    "wrong": (CORRECT, "self.put_category(joined, held, category, Some(TransactionId(*left)))?;", "self.put_category(TransactionId(joined.0 + 1), held, category, Some(TransactionId(*left)))?;"),
    "setter": (CORRECT, "self.put_category(joined, held, category, Some(TransactionId(*left)))?;", "self.put_category(joined, held, category.map(|(id, _)| (id, crate::storage::rules::Setter::Batch(self.batch))), None)?;"),
    # The two changes that the mutation job of CI made and no test noticed.
    "place": (CORRECT, "&& now.0 == before.0", "&& now.0 != before.0"),
    "third-account": (CORRECT, ".is_some_and(|ours| ours.iter().any(|ours| *ours != other))", ".is_some_and(|ours| ours.iter().any(|ours| *ours == other))"),
    "now": (CORRECT, "self.removed_then = Some(removed);", "self.removed_then = Some(history.removed_before(i64::MAX));"),
    # The test of the known fault (#432) without its waiver.
    "waived": (REACHABLE, "equal, ) { right.pop();", "equal && !equal, ) { right.pop();"),
    # A planted fault: when a new connection changes the amount of a purchase, the removed connection's report of the old amount stays.
    "twice": (SYNC, "let transaction = self.put(feed, identifier, &older, reported, applied)?; if !same", """let transaction = self.put(feed, identifier, &older, reported, applied)?;
        if held.removed_at.is_none() && held.facts.account == reported.account {
            for link in &older {
                if link.connection != feed.connection {
                    self.link(link.feed(), left, &format!("{}-stays", link.identifier))?;
                }
            }
        }
        if !same"""),
    # A planted fault: a purchase that was withdrawn and comes back in another account also stays, by the removed connection's report, where it was.
    "stays": (SYNC, "let transaction = self.put(feed, identifier, &older, reported, applied)?; if !same", """let transaction = self.put(feed, identifier, &older, reported, applied)?;
        if held.removed_at.is_some() && held.facts.account != reported.account {
            for link in &older {
                if link.connection != feed.connection {
                    self.link(link.feed(), left, &format!("{}-stays", link.identifier))?;
                }
            }
        }
        if !same"""),
    # A planted fault: such a purchase counts once more in the account it came back to.
    "more": (SYNC, "let transaction = self.put(feed, identifier, &older, reported, applied)?; if !same", """let transaction = self.put(feed, identifier, &older, reported, applied)?;
        if held.removed_at.is_some() && held.facts.account != reported.account {
            self.put(feed, &format!("{identifier}-more"), &[], reported, applied)?;
            self.put(feed, &format!("{identifier}-most"), &[], reported, applied)?;
        }
        if !same"""),
    # A purchase whose amount changed counts two times more.
    "third": (SYNC, "let transaction = self.put(feed, identifier, &older, reported, applied)?; if !same", """let transaction = self.put(feed, identifier, &older, reported, applied)?;
        if held.removed_at.is_none() && held.facts.account == reported.account && held.facts.amount != reported.amount {
            self.put(feed, &format!("{identifier}-more"), &[], reported, applied)?;
            self.put(feed, &format!("{identifier}-most"), &[], reported, applied)?;
        }
        if !same"""),
    # A purchase of the newest account is lost, or counted twice.
    "lose-last": (SYNC, """let transaction = if let Some(matched) = self.matching(feed, older, reported)? {
            applied.linked += 1;
            self.link(feed, matched, identifier)?;
            matched
        } else {
            applied.added += 1;
            self.add(feed, identifier, reported)?
        };
        self.link_again(older, transaction)?;""", """let transaction = if let Some(matched) = self.matching(feed, older, reported)? {
            applied.linked += 1;
            self.link(feed, matched, identifier)?;
            matched
        } else {
            applied.added += 1;
            self.add(feed, identifier, reported)?
        };
        self.link_again(older, transaction)?;
        let last: i64 = self.tx.query_row("SELECT max(id) FROM accounts", [], |row| row.get(0))?;
        if reported.account == last {
            self.tx.execute("UPDATE transaction_links SET removed_at = ?1 WHERE transaction_id = ?2 AND provider_connection_id = ?3", params![self.now, transaction.0, feed.connection.0])?;
        }"""),
    "add-last": (SYNC, """let transaction = if let Some(matched) = self.matching(feed, older, reported)? {
            applied.linked += 1;
            self.link(feed, matched, identifier)?;
            matched
        } else {
            applied.added += 1;
            self.add(feed, identifier, reported)?
        };
        self.link_again(older, transaction)?;""", """let transaction = if let Some(matched) = self.matching(feed, older, reported)? {
            applied.linked += 1;
            self.link(feed, matched, identifier)?;
            matched
        } else {
            applied.added += 1;
            self.add(feed, identifier, reported)?
        };
        self.link_again(older, transaction)?;
        let last: i64 = self.tx.query_row("SELECT max(id) FROM accounts", [], |row| row.get(0))?;
        if reported.account == last && !identifier.ends_with("-more") {
            self.put(feed, &format!("{identifier}-more"), &[], reported, applied)?;
        }"""),
}
file, old, new = BREAKS[sys.argv[1]]
text = open(file).read()
pattern = r"\s+".join(re.escape(word) for word in old.split())
text, found = re.subn(pattern, lambda _: new, text)
if found != 1:
    sys.exit(f"{sys.argv[1]}: the code to take out was found {found} times")
open(file, "w").write(text)
print(f"{sys.argv[1]}: taken out of {file}")
