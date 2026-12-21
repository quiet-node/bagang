# ADR-0023: Data model and money rules

- **Status:** Accepted
- **Date:** 2026-12-06
- **Amended:** 2026-12-06, how a time and a bank date are stored, and which code reads the clock (build-readiness audit)
- **Amended:** 2026-12-08, a CSV file in another currency is refused whole, as [ADR-0024](0024-file-import.md) decision 5 sets out (readiness audit, finding DEP-01)
- **Amended:** 2026-12-11, a provider link is unique among the links not removed, so a connection can link again a transaction it removed, and links are indexed by their transaction ([ADR-0006](0006-duplicate-removal.md) decisions 6 and 11, [#144](https://github.com/quiet-node/bagang/issues/144))
- **Amended:** 2026-12-11, removing a provider connection ends its links to pending transactions, and keeps its links to posted transactions live ([#155](https://github.com/quiet-node/bagang/issues/155))
- **Amended:** 2026-12-21, a Plaid transaction that the engine refuses is kept as a refusal and shown in sync status until the bank's latest word resolves it, so the bookmark never moves past a lost transaction (decision 36, [#257](https://github.com/quiet-node/bagang/issues/257))

## Context

The records so far decide what the engine keeps: a change journal with frozen bank facts ([ADR-0003](0003-change-journal-and-undo.md)), rules and categories with a kind ([ADR-0004](0004-rule-based-classification.md)), keys ([ADR-0005](0005-agent-keys.md)), one identifier per source on each transaction ([ADR-0006](0006-duplicate-removal.md)), held category requests ([ADR-0009](0009-owner-approval-for-category-changes.md)), and whole cents as integers ([ADR-0014](0014-standard-building-blocks.md)). No record lists the entities, the links between them, the rules the schema itself enforces, or what the sign of an amount means. The first ticket that writes to the database would otherwise invent them, and every later ticket would build on that guess.

Money needs exact rules. Plaid, OFX files, and CSV files each state amounts their own way, and a total that mixes two conventions is wrong without any error. Stripe represents an amount as an integer count of the smallest currency unit, as recorded in ADR-0014. SQLite leaves foreign key checks off unless each connection switches them on, as recorded in [ADR-0011](0011-database-access.md).

This record sets the entities and their invariants, the money rules, and the indexes the known queries need. The exact table definitions are written with the storage foundation ticket and must satisfy it.

## Decision

### Entities

1. **Accounts.** An account is one bank or credit card account. It holds a name, the provider connection and the provider's identifier for the account when it came from connecting a bank, the institution and the last four digits of the account as the provider reports them, and whether it is closed. The engine creates an account from the provider only in the connect step; a transaction for an account it does not know is skipped and reported. Owner commands create an account with no provider, for file import, and close an account ([ADR-0024](0024-file-import.md)). An account that belongs to a provider connection cannot be closed while the connection exists, and removing a connection closes its accounts. A closed account keeps its history, its transactions stay counted, and it accepts no import. When a new connection supplies an account of the same institution with the same last four digits as a closed account, the connect command asks the owner whether they are the same account. On yes, the closed account is reopened and joined to the new connection, whose transactions link to those already held ([ADR-0013](0013-bank-client-and-connecting-a-bank.md) decision 5). On no, a new account is created.
2. **Sources.** A source is where transactions come from: one provider connection, or one file import ([ADR-0006](0006-duplicate-removal.md) decision 3). A provider connection holds the Plaid environment it was made in, the provider's identifier for the connection, its access token ([ADR-0007](0007-secret-storage.md) decision 4), the bookmark for transaction changes, its last successful update, its last error, and the time it was removed, if it was. A removed connection is kept: polling it stops, its accounts are closed, and its links to posted transactions stay live, so its transactions stay counted, while its links to pending transactions are marked removed ([ADR-0013](0013-bank-client-and-connecting-a-bank.md) decision 13). Its environment must equal the environment stored with the Plaid keys, because one data folder holds one environment. A file import holds the account it names, the file's name and format, the time of the import, and whether the import is excluded.
3. **Sign-in sessions.** A sign-in session is a connect or repair session that waits for its result. It holds the connection it repairs, if any, and when its address expires. The server stores it and asks Plaid for the result, so a lost command does not strand a finished sign-in.
4. **Transactions.** A transaction is one bank transaction, held once however many sources supplied it. Its bank facts are frozen and only the provider changes them ([ADR-0003](0003-change-journal-and-undo.md) decision 3): the account, the amount, the posted date, Plaid's authorized date when present, and the description as received. On top of them it holds its state, pending or posted; the transaction it is marked as a duplicate of, if any; the pending transaction it replaced, if any; its current category, if any; and what set that category, either a rule or the batch of a direct change ([ADR-0004](0004-rule-based-classification.md) decision 6). A transaction holds no removed or excluded state of its own: removed is a state of a link, and excluded is a state of a file import.
5. **Links between a transaction and its sources.** A link records that one source supplied one transaction, with that source's own identifier for it: Plaid's transaction identifier, or the bank's identifier in an OFX file. A CSV row carries no identifier, so its link holds none. A match across sources adds a link and never a transaction ([ADR-0006](0006-duplicate-removal.md) decision 5). Links are kept. When a source removes a transaction, its link is marked removed by its source. A link is live when its source has not removed the transaction and its source is not an excluded import. A source is live for a transaction when its link to that transaction is live. Removing a provider connection ends only its links to pending transactions, which it can never post ([ADR-0013](0013-bank-client-and-connecting-a-bank.md) decision 13). Candidates for a match are the posted transactions of the account that are not marked as duplicates and have no live link to the arriving source, whatever their other links, so a later source can link to a transaction that has no live link, and that transaction is counted again. A provider connection can link again a transaction it removed, with a new link; the removed link is kept. When a removal leaves a purchase reported by another live source, the connection's link can move to it from another copy, as [ADR-0006](0006-duplicate-removal.md) decision 11 sets out: the old link is marked removed and a new one is added.
6. **Categories.** A category holds a name and a kind. The name is at most 40 characters on one line ([ADR-0008](0008-untrusted-bank-text.md) decision 9). The kind is spending, income, or transfer, and is required when the category is created. A category merged into another is kept, marked with the category it was merged into, and no longer offered. The engine ships with a starter set that covers all three kinds ([ADR-0004](0004-rule-based-classification.md) decision 8).
7. **Rules.** A rule holds a piece of merchant text of at least 3 characters and a category. A rule that is undone is kept and marked as no longer in force. Two rules in force never hold the same text, compared ignoring case and repeated spaces.
8. **Batches.** A batch is one task, applied atomically ([ADR-0003](0003-change-journal-and-undo.md) decision 4). It holds its time; its actor, which is one agent key, the owner, or the engine; the operation that created it, such as classify, a provider sync, or a file import; and the batch that undid it, if any. The actor and the operation decide who may undo it ([ADR-0003](0003-change-journal-and-undo.md) decisions 5 and 8). The batch that applies an approved category change has the owner as its actor, whichever path approved it, so only an owner command undoes it ([ADR-0009](0009-owner-approval-for-category-changes.md) decision 5). An update from the provider that changes nothing writes no batch. A preview runs the change and rolls it back, so it leaves no batch ([ADR-0025](0025-operation-contract.md)).
9. **Journal entries.** A journal entry belongs to one batch and holds the record and field it changed, the old value, and the new value. The time and the actor come from its batch. Entries are never updated or deleted.
10. **Keys.** A key holds its name, its kind (read-only, sorter, or full), the SHA-256 hash of the key, the batch that created it, and the time it was removed, if it was ([ADR-0005](0005-agent-keys.md)). A removed key's row is kept, so the journal can still name it and its name stays taken. Neither creating nor removing a key can be undone; a key created by mistake is removed.
11. **Category requests.** A category request holds the change asked for (create, rename, merge, or change the kind of a category) with its details, the key that asked, its state (waiting, approved, declined, or lapsed), the time it was made, how it was answered, and the batch that applied it, if any. An answer given through the client's dialog is recorded as "answered through the client"; the other way is an owner command. A decline in the client's dialog ends the request. A cancel, or no answer, leaves it waiting, and the owner can still approve or decline it by command. A request that waits 7 days lapses. A second identical request while one is waiting is refused with the identifier of the waiting one.
12. **Scheduled jobs.** A scheduled job, such as the bank poll every 4 hours or the daily backup, holds the time of its last run, the result of that run, and the time of its next try. One job runs at a time. A job that fails is tried again after 15 minutes. A last-run time that lies in the future counts as due.
13. **What the database does not hold.** The Plaid keys and the Plaid environment are in the key file ([ADR-0007](0007-secret-storage.md)). The port and the backups folder are in `settings.json` in the data folder. Reads and refused requests are lines in the engine's log files, in the `logs` folder of the data folder, one file a day, 14 kept. No table records reads or refusals.

### Invariants the schema enforces

14. **Every table is strict.** SQLite refuses a value of the wrong type.
15. **Every reference between entities is a foreign key,** and foreign key checks are on. Only the upgrade runner switches them off, and it runs `PRAGMA foreign_key_check` before it commits ([ADR-0017](0017-data-folder-backups-and-upgrades.md)).
16. **No table uses `ON DELETE CASCADE`.** Nothing that the journal refers to disappears as a side effect.
17. **A source identifier is unique within its source, among the links not removed.** A link with no identifier, from a CSV row, is exempt. A provider identifier whose link was removed can name one new live link.
18. **A transaction has at most one link to each source that is not removed.** This is the rule that matching is by count ([ADR-0006](0006-duplicate-removal.md) decision 6). A file import never removes a link, so it has at most one link to each transaction.
19. **Category names are unique, ignoring upper and lower case.**
20. **Key names are unique and never reused.** The row of a removed key is kept, so its name cannot be taken again.
21. **Amounts are integer columns that hold an `i64` count of cents.** No column holds money as a floating-point number.

### Money rules

22. **An amount is an `i64` count of cents. Positive means money left the account. Negative means money entered it.** The same rule holds for every kind of account. A purchase of $12.34 on a credit card is 1234 and its refund is -1234. A salary paid into a checking account is negative. A credit card payment of $500 is 50000 on the checking account and -50000 on the card. A refund reduces its category ([ADR-0004](0004-rule-based-classification.md) decision 8).
23. **Each source is mapped to that rule at the edge, and the mapping is written down per source:**

| Source | Sign as received | Stored amount |
|--------|------------------|---------------|
| Plaid | Positive means money left the account | As received |
| OFX and QFX file | Positive means money entered the account | Sign reversed |
| CSV file, one amount column | As stated on the import command | Mapped by the sign rule on the command |
| CSV file, debit and credit columns | Two columns of amounts | Debit positive, credit negative |

24. **An amount is parsed from its decimal text, exactly.** It never passes through a floating-point number. An amount with more than two decimal places is refused.
25. **A transaction that is not in US dollars is not stored.** The report of a sync, or of an OFX or QFX import, counts it as skipped. A CSV file states its currency on the import command, and a file in any other currency is refused whole ([ADR-0024](0024-file-import.md) decision 5).
26. **One type holds cents and offers only checked arithmetic.** An overflow is an error, never a wrapped value. The release profile keeps overflow checks on. Lints refuse floating-point arithmetic and lossy casts ([ADR-0026](0026-test-strategy-and-engineering-standards.md)).
27. **The transaction date is the date the bank posted it:** Plaid `date`, OFX `DTPOSTED`, and the CSV column named on the import command. It is a calendar date with no time zone. Plaid's `authorized_date` is stored beside it when present. Overview periods and duplicate matching use the posted date.
28. **A pending transaction is stored and can be classified.** It is not matched across sources and is not counted in spending. It is linked to its posted version through the provider's own pending identifier, `pending_transaction_id`, inside the same write transaction as the update, after its added, modified, and removed transactions have been applied. When the posted version is linked to a transaction the engine already holds, that transaction keeps its category, and the pending transaction's category fills it only when it has none. When the posted version is added as a new transaction, it takes the pending transaction's category. Rules run only for a posted transaction that still has no category after this step. A category that carries over is journaled on the posted transaction with the batch or rule that first set it, and that journal entry does not count as a later change to it. Undoing that batch or rule therefore also reaches the posted transaction, unless its category was changed again since ([ADR-0003](0003-change-journal-and-undo.md) decision 5).
29. **One predicate defines what is counted, and every total uses it:** posted, not marked as a duplicate, and with at least one live link to a source (decision 5). A removal by the provider therefore stops counting a transaction only when no other live source still reports it, and excluding an import stops counting only the transactions no other live source supplied. It is written once in the engine. The overview's lines (spending per category, income, transfers with total and count, and uncategorized with total and count) are totals over this set. The pending line totals and counts the pending transactions that meet the rest of the predicate: not marked as a duplicate, and with at least one live link. The work queue lists a transaction when it has no category, is not marked as a duplicate, and has at least one live link, whether it is pending or posted. A transaction that no live source reports does not wait in the queue.

### Times and dates

30. **Every time is stored in UTC.** This covers batch times, key creation and removal, sync results, and scheduled job runs. A time is an INTEGER of milliseconds since the Unix epoch; a bank date is TEXT YYYY-MM-DD. Only `main` at startup, the adapters, and the scheduler read the clock; they pass the current time into engine functions. Startup reads it to name the backup made before an upgrade ([ADR-0017](0017-data-folder-backups-and-upgrades.md) decision 9).
31. **Bank dates are stored as calendar dates.** A posted date or an authorized date has no time and no time zone, so it never shifts when it is shown in another zone.

### Indexes

32. **The known queries get an index each:**
    - **Source identifier lookup:** links by source and identifier, whatever their state. For a file import, the uniqueness rule of decision 17 provides it; a provider connection has its own index, because its uniqueness covers only the links not removed.
    - **Matching across sources:** transactions by account, posted date, and amount.
    - **The work queue:** transactions with no category, in date order (decision 29).
    - **Journal by batch:** journal entries by their batch.
    - **Transactions by rule:** transactions by the rule that set their category, for undoing a rule and for correcting one.
    - **Links by transaction:** links by their transaction, for each match, the counted set, and the work queue.
33. **No other index is added until a query needs it.**

### Table definitions and the storage boundary

34. **The exact table definitions are written with the storage foundation ticket, test first, and must satisfy this record.** A test checks each invariant of decisions 14 to 21 against the real schema. A later change goes through an upgrade ([ADR-0017](0017-data-folder-backups-and-upgrades.md)).
35. **The storage boundary of [ADR-0002](0002-sqlite-storage.md) is a module boundary.** It is not a trait, and no second database is designed for.

### Refused provider transactions

36. **A Plaid transaction that the engine refuses is kept as a refusal, never lost past the bookmark.** Added 2026-12-21 ([#257](https://github.com/quiet-node/bagang/issues/257)). Plaid sends each change once: after the bookmark moves past it, the change never comes back. A transaction in US dollars is refused for one of three reasons: its amount has more than two decimal places (decision 24), it cannot be read, or it names an account the engine does not know (decision 1). The refusal of decision 24 stands: a refused transaction is never stored as a transaction, never counted, and never given a guessed amount. Instead the sync stores one refusal for it and still moves the bookmark, so one bad transaction never stops every later sync.
    - **What a refusal holds.** The connection, Plaid's transaction identifier, Plaid's account identifier, the amount exactly as the bank wrote the number, the date, and the reason, each as received and each empty when it is missing or cannot be read. The amount is kept only when it is written as a number and the date only when it has the form YYYY-MM-DD; the schema refuses anything else. A refusal holds no description and no other bank text ([ADR-0008](0008-untrusted-bank-text.md)).
    - **A refusal is not a bank fact.** The bank facts of decision 4 belong to a transaction that is counted and classified. A refusal is neither: it is the engine's record that the bank reported something it could not take in. Its received fields are still frozen, as evidence of what the bank sent, and only the provider sync writes or resolves a refusal. No client changes one.
    - **The bank's latest word resolves it.** When the same identifier later arrives in a readable form, the transaction is taken in as usual and the refusal is marked resolved as readable. When the bank removes the identifier, the refusal is marked resolved as removed. When it is refused again, the open refusal is marked resolved as refused again and a new refusal is stored. Inside one update the later word wins: a removal of the identifier wins over its refusal, and a readable copy sent after the refusal wins over it. At most one refusal per identifier and connection is open. A refusal is never deleted; its resolution is set once.
    - **Every change is journaled.** Storing a refusal and resolving one are changes in the provider sync's batch, each with its journal entry in the same database transaction (ADR-0003 decisions 1 and 4). The batch is never undone, like every provider sync.
    - **The owner sees it.** Accounts and sync status lists, per connection and reason, the count of refusals still open, with a plain warning that those transactions are not counted, so totals can be lower than the bank reports ([ADR-0025](0025-operation-contract.md)). It serves no identifier, amount, or date of a refusal. A transaction that is not in US dollars stays skipped and unstored, as decision 25 sets.

## Alternatives considered

- **A decimal number type.** Exact, but heavier than needed for one currency whose smallest unit is the cent. ADR-0014 already rejects it.
- **Floating point.** It cannot hold most amounts in cents exactly, such as 0.10, and sums drift. A wrong total would give no error.
- **Negative means money left the account.** The convention of OFX files and of many bank statements. Plaid, the first and main source, uses the opposite. Either choice needs one conversion for some source, so the engine takes Plaid's and leaves its main path unconverted. Spending totals are then positive numbers.
- **Event sourcing.** Already rejected in ADR-0003: it constrains every later design choice for benefits this workload does not need.
- **An abstraction over several databases.** A trait with a second backend in mind costs design and tests now for an offering that is not planned. ADR-0002 limits that future work to the storage module. The foundation audit found that "a second backend can be added" invited this abstraction.
- **Access records as database rows.** Every read would wait for the single writer, and a flood of refused requests would grow the database. They are log lines instead.

## Consequences

- Every amount is converted once, at the edge. A wrong mapping for one source flips every amount from it, so each mapping is covered by tests ([ADR-0026](0026-test-strategy-and-engineering-standards.md)).
- Spending is positive and income is negative in storage. Code that totals or shows income has to account for the sign.
- An `i64` count of cents reaches far beyond any household's total. An overflow can come only from a defect, and checked arithmetic turns it into an error.
- A transaction in another currency is skipped and counted in the report, and a CSV file in another currency is refused. An owner with such an account does not see it in the engine.
- Spending lags until a transaction posts. Pending amounts are shown on their own line and are never lost from view.
- Nothing is erased, so rows for removed keys, undone rules, merged categories, and excluded imports stay. Their size is small next to the transactions.
- The schema is fixed before the first write. Every later change pays for an upgrade with a backup.

## Open items

- The stored form of the old and new values in a journal entry, settled with the table definitions.
