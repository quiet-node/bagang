# Foundation audit, 2026-12-06

- **Scope:** the product requirements, the 22 decision records, the repository files, and the 26 GitHub issues, as they stood at commit `54bf3e6`.
- **Method:** eleven auditors each read the whole corpus from one angle (product, architecture, data, security, agent boundaries, performance, process, tickets, traceability, consistency, simplicity). Four more checked external facts against primary sources on the web. Every finding was then attacked by one or two independent verifiers who opened the cited text. A final critic looked for what all of them missed. 258 agent runs in total.
- **Result:** 199 findings. 2 were refuted. Most of the rest were confirmed with a lower severity than first claimed. After merging duplicates they come to the 62 findings below.
- **Verdict:** the core design is sound and stays. The defects sit at the seams between records, in rules that were never written down, and in the order of the plan.

## What was challenged and holds

These decisions were attacked and survived. They are not reopened.

- SQLite with one writer, write-ahead mode, FULL durability, and a full flush on macOS.
- The change journal written in the same transaction as the change, with frozen bank facts and nothing erased.
- Whole cents as integers. No decimal type and no floating point.
- Duplicate removal with no date window, by count, linking and never discarding.
- Rules held by the engine. The agent proposes, the engine records and applies. No model computes money.
- Classify acts only on unclassified transactions. Changing a decision is a separate operation.
- Three kinds of key, with the sorter key limiting what can be read.
- No prompt-injection detector. Limit the damage, clean the text, label the text.
- Owner-only commands on a Unix socket and never on the HTTP port.
- One program, one always-on server, rusqlite, rmcp pinned, the hand-written Plaid client.
- Upgrade in one transaction after a backup, and refusal of a newer database.
- One required check, one owner approval after the last push, an empty bypass list, a separate identity for agents.
- AGPL-3.0, public from the first commit.

## Decisions

Each decision below is binding on the documents it names. Where it reverses an earlier decision, the record keeps the old choice under "Alternatives considered" with the reason it was dropped.

### D1. Undo is limited by channel

1. The agent Undo operation accepts only a batch that was created by an agent change operation: classify, correct, or an earlier agent undo.
2. A batch created by a provider sync is never undone, by anyone. Bank facts stay frozen.
3. A batch created on the owner channel (key creation and removal, a file import, a duplicate mark, an excluded import, an approved category change, a restore) can be undone only by an owner command, and only where the record for that command says it can. Key removal and restore cannot be undone.
4. An undo that would change the category list is a category change. An agent key cannot perform it.
5. Undo names one batch by its identifier. It never means "the last batch". A batch that has already been undone is refused, with the identifier of the batch that undid it.
6. Undoing a batch that created a rule returns to the work queue every transaction whose current category was set by that rule. Its cost follows the number of those transactions, not the size of the batch.

Applies to ADR-0003, ADR-0004, ADR-0005, ADR-0006, and the PRD.

### D2. The trust boundary is stated honestly

1. Key limits are enforced by the engine against an agent that cannot run programs under the owner's account: an agent connected through MCP with no terminal, or an agent whose commands are confined by a sandbox.
2. An agent that can run programs under the owner's account has the owner's power. It can reach the owner channel, the database file, and the Plaid key file. No key limits it. This was already recorded in ADR-0010. It is now stated wherever the key limits are claimed: the PRD vision, PRD section 5, ADR-0005, and ADR-0008.
3. One setup rule follows. An agent that works unattended, or that reads bank text, is connected through MCP and is given no terminal under the owner's account. The command-line tool is for the owner and for agents the owner supervises.
4. The command-line tool stays the primary interface for supervised use. Running the engine under a separate account stays on the roadmap as the measure that closes this gap.

### D3. An agent key never approves a category change

1. The agent operation that approved a held request is removed. An approval reaches the engine in two ways only: the client's own dialog, where the client supports MCP elicitation, or an owner command on the owner channel.
2. An agent can request a change and can read whether its request is waiting, approved, or declined.
3. A second identical request while one is waiting is refused and returns the identifier of the waiting request.
4. A held request lapses after 7 days.
5. The journal records an approval through the client's dialog as "answered through the client". It is not proof that the owner answered. A client is listed as supported for this path only after it has been seen to show the dialog itself.
6. Changing the kind of a category is a fourth category change, with the same approval.
7. Kind is required when a category is created. Two categories of different kinds cannot be merged. A merge re-points rules and transactions as journaled entries.

This replaces decision 3 of ADR-0009. The reason: on the relayed path the same agent could request and approve, so a language model decided an authorization.

### D4. Transfers are shown, and the sorter key cannot assign them

1. The overview reports four lines beside spending per category: income, transfers (total and count), pending (total and count), and uncategorized (total and count). Nothing that is left out of spending is left out silently.
2. A sorter key can classify into spending and income categories only. A category of the transfer kind needs a full key.
3. The claim that an agent cannot hide spending is replaced by what is true: an agent cannot remove a transaction from the record, and a transaction classified as a transfer appears in the transfer line of the overview.
4. The claim that a misled sorter can disclose only the work queue is corrected: it can also disclose the merchant text held in rules.

### D5. Money rules

1. An amount is an `i64` count of cents. Positive means money left the account. Negative means money entered it. The same rule holds for every kind of account.
2. Each source is mapped to that rule at the edge, and the mapping is written down per source: Plaid (positive already means money out), OFX (the sign is reversed), and CSV (stated on the import command).
3. An amount is parsed from its decimal text, exactly. It never passes through a floating-point number. An amount with more than two decimal places is refused.
4. A transaction that is not in US dollars is not stored. The sync or import report counts it as skipped.
5. One type holds cents and offers only checked arithmetic. Release builds keep overflow checks on. Lints refuse floating-point arithmetic and lossy casts.
6. The transaction date is the date the bank posted it: Plaid `date`, OFX `DTPOSTED`, and the CSV column named on the import command. It is a calendar date with no time zone. Plaid's `authorized_date` is stored beside it when present. Overview periods and duplicate matching use the posted date.
7. A pending transaction is stored and can be classified. It is not matched across sources and is not counted in spending. It is linked to its posted version through the provider's own pending identifier, after the whole update has been applied, and its category carries over.
8. One predicate defines what is counted, and every total uses it: posted, not removed by the provider, not marked as a duplicate, not excluded.

### D6. A sync or an import is one transaction

1. The engine holds every page of one Plaid update in memory and applies the added, modified, and removed transactions together with the new bookmark in one write transaction, after the last page has arrived.
2. A file import is one write transaction. If any row cannot be read, the whole file is refused and the report names the rows.
3. "Long jobs save in small batches" (ADR-0011 decision 7) is withdrawn. The word "batch" now has one meaning: a journal batch.
4. An update from the provider that changes nothing writes no journal entry.

The reason: pages stored before the bookmark moved could leave a transaction that the provider added and then removed, counted forever.

### D7. Every agent write is safe to repeat

No general idempotency key is added. Each write is repeatable by its own rule: classify skips and reports what is already classified, correct states the category it expects to replace and is refused when the current one differs, undo names a batch and refuses one already undone, and a category request refuses a twin. A request whose time limit passes still runs to completion, and the error says the outcome is unknown and that sending again is safe. A test calls every write twice.

### D8. Backup, restore, and upgrade

1. A backup is made with `VACUUM INTO` to a temporary name in the backups folder, checked with `PRAGMA quick_check`, then renamed. Only then is the oldest of the 14 removed.
2. A backup is made before every upgrade. It is named with both versions and the time, and is kept outside the 14. The last 3 are kept, so a server that fails and restarts does not fill the disk.
3. The backups folder is a setting in `settings.json`. When that folder cannot be reached, the daily backup fails and the status reports it. A backup before an upgrade is written to the data folder instead, and the status reports that.
4. Restore is an owner command carried out by the server. It checks the backup file, refuses one from a newer version, stops serving, backs up the current database, replaces the database file through a temporary file and a rename, removes the old write-ahead files, reopens, upgrades if needed, and resumes. It then lists every key that is active, because a key removed after the backup was made is active again.
5. The upgrade runner switches foreign key checks off before the transaction, runs `PRAGMA foreign_key_check` before it commits, and switches them back on. No table uses `ON DELETE CASCADE`.
6. On macOS both `fullfsync` and `checkpoint_fullfsync` are on.
7. At every start the engine refuses to run if the data folder, the database, or the key file can be opened by another account.

### D9. Access records go to the log file, not the database

1. Reads and refused requests are written as lines in the engine's own log file. They are not database rows. A read therefore never waits for the writer, and a flood of refused requests cannot grow the database.
2. The engine writes its logs to a `logs` folder inside the data folder, one file a day, and keeps 14.
3. No log line holds a key, a token, bank text, or a category name written by an agent. A transaction is named by its identifier.
4. The combined view of changes and reads is withdrawn from version 1. History shows the change journal.

This replaces decisions 6 and 7 of ADR-0003.

### D10. The data model is decided before the first write

A new record, ADR-0023, sets the entities, the invariants the schema itself enforces, the actor recorded on each batch (an agent key, the owner, or the engine), the rule that a key name is never reused, and the indexes the known queries need. The storage boundary of ADR-0002 is a module boundary. It is not a trait, and no second backend is designed for.

### D11. What a rule matches

1. A rule holds a piece of merchant text and a category. It matches a transaction when the transaction's description contains that text, ignoring case and repeated spaces.
2. The text is at least 3 characters and must match the transaction being classified, or the request is refused.
3. When several rules match, the longest text wins. On a tie the older rule wins.
4. Creating a rule also classifies every matching transaction in the work queue, in the same batch, and the response says how many.
5. Correcting a rule re-points the transactions that rule classified, in the same batch. Transactions classified directly are left alone.
6. A second rule with the same text is refused and the error points to the correct operation.

This is the version 1 default. It is revisited with the accuracy measured on real data.

### D12. File import gets a record and tickets

A new record, ADR-0024, covers file import. OFX and QFX come first, because they carry the bank's identifiers and a defined sign. CSV follows, with the columns, the date format, and the sign named on the command and no guessing. The owner can create an account that has no provider, can close an account, and can exclude every transaction of one import when a file was imported into the wrong account. File import stays in version 1 and is built after the Plaid path.

### D13. One operation contract

A new record, ADR-0025, lists every operation once, with the kinds of key that may use it. Each operation is one function in the engine, and the authorization check lives inside it. The command-line route and the MCP tool are thin adapters over that function. The record also sets the response envelope, the single labeled field for bank text, the page limit for every list (50 items, a cursor, and a total), the limit of 50 transactions for one classify call, a request size limit of 1 MiB, and the rule that every change operation accepts a preview flag that runs the change and rolls it back.

### D14. The owner channel

1. The server builds two routers. The owner router is mounted on the Unix socket only. ADR-0014 decision 2 is corrected.
2. The socket is `owner.sock` inside the data folder. The server refuses to start when the path is 104 bytes or longer.
3. `bagang status` is an owner command and needs no key.
4. Connecting a bank is owned by the server. The sign-in session is stored, and the server polls for its result. A lost command does not strand a finished sign-in.

### D15. Development never touches real data

1. One variable, `BAGANG_DATA_DIR`, moves the data folder for the server and for the command-line tool. The port is read from the settings file in that folder.
2. Only a build made by the release workflow may use the default data folder and the default port. Every other build refuses both.
3. Tests use a temporary folder and a port of their own.
4. The Plaid environment is stored with the keys. One data folder holds one environment. Sandbox data lives in a folder of its own.

### D16. Plaid details

1. Every sign-in session asks for 730 days of history. Plaid's default is 90 days and cannot be changed after the connection is made.
2. Repairing a connection uses Plaid's update mode on the existing connection. It never creates a new one, because a new one uses a Trial slot that is never given back.
3. The first sync reads Plaid's update status and reports "initial import still running" until the history is complete.
4. A transaction for an account the engine does not know is skipped and reported. The engine does not create an account outside the connect step.
5. The bank poll runs every 4 hours while the engine runs.
6. The Plaid client is tested on every pull request against recorded responses. Calls to the live Sandbox run in a separate workflow that the owner starts, with Sandbox keys held as repository secrets. They are not part of the required check.
7. The risks record the eligibility rule of the Trial plan and the clause of Plaid's developer policy on sharing end-user data. The question to Plaid is asked before the public release.

### D17. Scheduler

One job runs at a time. A job that fails is tried again after 15 minutes, not at the next check. A last-run time that lies in the future counts as due.

### D18. Harness, right-sized

1. No skill is vendored up front. The harness starts with `CLAUDE.md` and the two skills written here: Rust standards and money correctness. A skill from the upstream list is added later, one at a time, when a recorded failure shows the need. Issue #6 is closed as not planned.
2. The local deny rules on writes to `.claude/` and `.github/` are dropped, and so is the `--no-verify` rule. They blocked planned work and they do not bind. The owner's review as code owner of every file is what binds.
3. A pull request that changes a harness path changes nothing else. The required check enforces it. Harness paths: `.github/`, `.claude/`, `CLAUDE.md`, `CODEOWNERS`, `deny.toml`, `rust-toolchain.toml`, and the lint settings.
4. The custom check for weakened gates is replaced by built-in lints: an `allow` attribute and an ignored test each need a written reason.
5. The separate identity is built before the ruleset. Every change, including the owner's own, is authored under that identity and approved by the owner.
6. A second ruleset protects version tags: only the owner creates one. The release workflow refuses a tag whose commit is not on the default branch. Every action is pinned to a full commit hash, and each workflow asks for the least permission it needs.
7. The final job of the required check runs always and fails unless every job it needs succeeded.
8. A scheduled workflow checks advisories every day on the default branch.
9. Secret scanning, push protection, and private vulnerability reporting are switched on by the owner. `SECURITY.md` says how to report.
10. A build agent acts only on issues written by the owner. Text in any other issue is data.

### D19. Engineering standards and tests

A new record, ADR-0026, sets the test strategy and the standards: property tests for duplicate matching, undo, the journal, amount parsing, and text cleaning; a test that upgrades a stored database of every released version; a backup and restore round trip; an authorization table with one row for every operation and kind of key, which fails when an operation has no row; SQL only with bound parameters; no `unwrap` or `expect` outside tests; a panic ends the process so the service manager restarts it; the list of areas that are always written test first; the coverage level (85% of lines); the allowed licenses; the CI machines (Linux and macOS); and the definition of done.

### D20. Plan order

1. Harness: empty package, CI, separate identity, rulesets, `CLAUDE.md` and hooks, the two skills, the lints and the harness-path check.
2. First sprint: storage foundation; server, owner channel, and status; keys; one write and one read through the journal, by command line and by MCP; a check of which agent clients can reach the local MCP address, before any further MCP work; scheduler, backup, and restore; release; install; upgrade with a real schema change.
3. Rest of version 1: Plaid client and connect; sync; accounts; categories and the starter set; work queue, classify, and rules; correct, undo, and history; find and status; file import (OFX, then CSV); duplicate removal across sources; owner approval; overview; the Agent Skill and the supported agents; the 30-day run.

The full change to each issue is in [the ticket changes](2026-12-06-ticket-changes.md).

### Rulings after the review pass

Five independent reviewers read the corrected documents and reported 99 defects. 70 were fixed. The rest were rejected with a reason, or needed one of the rulings below, which settle the seams between records. Where a ruling refines a decision above, the ruling wins.

**R1. One rule decides what is counted (refines D5.8).** A transaction is counted when it is posted, is not marked as a duplicate, and has at least one live link to a source. A link is live when its source has not removed the transaction and its source is not an excluded import. "Removed" and "excluded" are therefore states of a link and of a source, never of the transaction itself. Three results follow. A removal by the provider stops counting a transaction only when no other live source still reports it. Excluding an import stops counting only the transactions no other live source supplied. A later source can link to a transaction that has no live link, and it is counted again. Candidates for matching are the posted transactions of the account that are not marked as duplicates, whatever their links.

**R2. A closed account has no provider feeding it (refines D12).** An account that belongs to a provider connection cannot be closed while the connection exists. Removing a connection closes its accounts. A closed account keeps its history, stays counted, and accepts no import.

**R3. A category already on a matched transaction wins.** When a posted transaction from the provider is linked to a transaction the engine already holds, that transaction keeps its category. The category of the pending version carries over only when the transaction held has none.

**R4. Key creation is not undone.** The owner removes the key.

**R5. Two rules have the same text when they are equal ignoring case and repeated spaces.**

**R6. A category request has four states: waiting, approved, declined, lapsed.** Decline in the client's dialog ends the request. Cancel, or no answer, leaves it waiting, and the owner can still approve or decline it by command until it lapses.

**R7. Preview belongs to every agent change operation.** Owner commands do not take the flag.

**R8. The request time limit is 30 seconds.** It bounds the engine's handling of one request. Waiting for an answer in a client's dialog is not bounded by it. The held request waits, up to its 7 days.

**R9. The allowed licenses are listed once, in ADR-0020.** Other records link to it.

**R10. Find filters are decided in the find ticket.** They are an open item in ADR-0025 until then.

A second verification walked nine failure and attack stories against the corrected text. It confirmed that the undo, sync, and authorization stories hold, and it produced the rulings below.

**R11. Only a build made by the release workflow may use the default data folder and the default port (refines D15.2).** The workflow marks the build when it compiles it. Every other build, including one compiled locally with the release profile, refuses both and needs `BAGANG_DATA_DIR`.

**R12. A backup is made before every upgrade, with no reuse (replaces the reuse rule in D8.2).** The last 3 are kept, so a server that fails and restarts cannot fill the disk. A reused backup could be older than the data it was meant to protect.

**R13. Restore stops serving before it backs up the current database (reorders D8.4).** The server stops accepting requests, lets a running sync, import, or job finish, starts no new one, and only then backs up, replaces, reopens, and resumes. No change reported as saved can fall between the backup and the replacement.

**R14. The work queue lists a transaction when it has no category, is not marked as a duplicate, and has at least one live link.** A transaction no live source reports does not wait in the queue.

**R15. A category change is an owner batch, whichever path approved it.** The approval is the owner's act, by dialog or by command. Only an owner command undoes it.

**R16. Order when a posted transaction replaces a pending one (completes R3).** The link is made inside the same write transaction as the update. If the posted transaction matches one already held, the held category wins, and the pending category fills it only when it is empty. If the posted transaction is new, it takes the pending transaction's category. Rules run only for a transaction that still has none.

**R17. Undo follows a transaction to its posted version.** A carried category is journaled on the posted transaction with the batch or rule that first set it. Undoing that batch or rule reaches the posted transaction, unless it was changed again since.

**R18. A removed connection is kept, marked with the time it was removed.** Its accounts are closed. Its links stay live, so its transactions stay counted. Connecting, repairing, and removing a connection are not undone.

**R19. A sorter key lists categories and rules and cannot ask why a transaction has its category.** Explaining a transaction needs a read-only or full key. The sorter's disclosure is then the work queue and the merchant text in rules, as D4.4 says.

**R20. "A build agent acts only on issues written by the owner" (D18.10) is guidance.** It lives in `CLAUDE.md`, which a model can ignore. What binds is the owner's approval of every pull request.

**R21. Restore is refused while a bank sign-in is waiting for its result (completes R13).** The owner finishes or cancels the sign-in first. A finished sign-in can then never write its token into a database that is about to be replaced.

**R22. Reconnecting a bank does not double its history.** An account keeps the institution and the last four digits the provider reports. When a new connection supplies an account, the connect command shows any closed account of the same institution with the same last four digits and asks the owner whether it is the same account. On yes, the account is reopened and joined to the new connection. The new connection is a new source, so its transactions are linked to the ones already held by the ordinary matching rule. On no, a new account is created.

**R23. A restore keeps a bank connected only if the connection existed when the backup was made and still exists at the provider.** At the next sync the engine marks a connection the provider no longer knows as removed and reports it. A connection made after the backup is lost with its Trial slot. The restore command says so before it runs.

## Findings

Severity is the value after verification. Kind: D is a confirmed defect, R is a risk, I is an improvement.

| # | Sev | Kind | Finding | Resolved by |
|---|-----|------|---------|-------------|
| 1 | High | D | "A full key can undo any batch" let an agent undo a key removal, a sync, or an owner action. | D1 |
| 2 | High | D | Key limits are claimed without condition, but do not hold for an agent with a terminal, which is the primary interface. | D2 |
| 3 | High | D | ADR-0014 served the same routes on the HTTP port and on the keyless owner socket. | D14 |
| 4 | High | D | Restore had no command, no procedure, and no test. | D8 |
| 5 | High | D | No data model existed. The first write ticket would have invented one. | D10 |
| 6 | High | D | The sign of an amount, the conversion to cents, and non-dollar amounts were undefined. | D5 |
| 7 | High | D | Sync pages were stored before the bookmark moved, so a restart could leave a phantom transaction counted forever. | D6 |
| 8 | High | D | Development and test builds shared the real data folder and port. A branch with a schema change would upgrade the owner's real database. | D15 |
| 9 | High | D | File import is in version 1 scope with no record, no ticket, and no format. | D12 |
| 10 | High | D | What a merchant is, and how a rule matches, was decided nowhere. | D11 |
| 11 | High | D | The release path was outside the only binding gate: any writer could push a tag and publish. | D18.6 |
| 12 | High | D | Money correctness rested on guidance alone: release builds wrap on overflow and floats were not refused. | D5.5, D19 |
| 13 | High | D | No test strategy for money invariants. | D19 |
| 14 | High | D | The upgrade ticket needed the backup that a later ticket built, and forced no schema change. | D20 |
| 15 | High | D | No ticket built the owner channel or key management, though the first write ticket needs a key. | D20 |
| 16 | High | D | Undo, history, find, correct, the Agent Skill, and restore had no ticket. | D20 |
| 17 | High | D | Local deny rules blocked the paths later tickets must write, and the ruleset made the owner's own pull requests unmergeable before the second identity existed. | D18.2, D18.5 |
| 18 | High | I | 22 vendored skills gated all product code, with no evidence of value. | D18.1 |
| 19 | Medium | D | A relayed approval let the requesting agent approve itself. | D3 |
| 20 | Medium | D | Any classifying agent could hide spending by classifying it as a transfer. | D4 |
| 21 | Medium | D | Pending and posted transactions, and which date counts, were undefined. | D5.6, D5.7 |
| 22 | Medium | D | The life of an account was undefined: file-only, closed, re-linked, removed. | D12, D16.4 |
| 23 | Medium | D | Plaid history depth was not set. The default of 90 days is permanent for a connection. | D16.1 |
| 24 | Medium | R | "Repair uses the same steps" would create a new connection and burn a Trial slot. | D16.2 |
| 25 | Medium | D | The pending-to-posted link was never specified. | D5.7 |
| 26 | Medium | R | Agent writes had no rule for a repeat after a timeout or a dropped stream. | D7 |
| 27 | Medium | R | Two agents could overwrite each other's correction. | D7 |
| 28 | Medium | R | Every read wrote a durable row through the single writer. | D9 |
| 29 | Medium | R | The backup method, its check, and its rotation were unspecified. | D8.1 |
| 30 | Medium | R | A failing upgrade under keep-alive made a new backup at every restart. | D8.2 |
| 31 | Medium | R | A single-transaction upgrade conflicts with foreign key checks. | D8.5 |
| 32 | Medium | R | A backups folder on a missing disk blocked every start after an upgrade. | D8.3 |
| 33 | Medium | D | No page size or response limit on any list. The first import could overflow an agent's context. | D13 |
| 34 | Medium | D | Preview was promised for every change and left open in ADR-0003. | D13 |
| 35 | Medium | D | The approval operation was missing from the list of operations. | D3 |
| 36 | Medium | D | No single contract for the operations. Authorization could be written twice. | D13 |
| 37 | Medium | D | Category kind, merge across kinds, and changing a kind were undefined. | D3.6, D3.7 |
| 38 | Medium | D | The effect of a new or corrected rule on transactions already held was undefined. | D11.4, D11.5 |
| 39 | Medium | D | Undo let a full key change the category list without approval. | D1.4 |
| 40 | Medium | D | The owner had no remedy for a file imported into the wrong account. | D12 |
| 41 | Medium | R | Sandbox and real data could mix in one database. | D15.4 |
| 42 | Medium | D | The required check could pass when a needed job failed, and could be edited inside the pull request it judges. | D18.3, D18.7 |
| 43 | Medium | D | Where Sandbox tests run, and who holds the keys, was undecided. | D16.6 |
| 44 | Medium | D | No logging standard stood behind "secrets are never shown". | D9 |
| 45 | Medium | D | CI machines were undefined. The macOS-only flush path was never run. | D19 |
| 46 | Medium | R | A panic on the writer thread left a live server that could not save. | D19 |
| 47 | Medium | D | Advisories were checked only when a pull request ran. | D18.8 |
| 48 | Medium | D | The agent alone decided whether a change was delicate. | D19 |
| 49 | Medium | D | Security problems were invited as public issues. | D18.9 |
| 50 | Medium | R | Public issues are an instruction path into build agents. | D18.10 |
| 51 | Medium | D | rmcp's default features pull in chrono, which the advisory database flags, so the dependency check would fail. | ADR-0012 |
| 52 | Medium | R | Origin and Host checks are two separate rmcp settings, and neither was named. | ADR-0012 |
| 53 | Medium | R | The optimize command fails on a read-only connection. | ADR-0011 |
| 54 | Medium | R | On Linux a Homebrew service stops at the last logout unless lingering is on, and its restart behavior differs from macOS. | ADR-0015 |
| 55 | Medium | R | The Linux build baseline was unpinned. | ADR-0022 |
| 56 | Medium | D | The freshness and accuracy metrics had no method and no poll interval. | D16.5, PRD section 4 |
| 57 | Low | D | File modes were set only when the folder was created. | D8.7 |
| 58 | Low | D | The scheduler allowed overlapping runs, retried every minute, and had no rule for a clock set back. | D17 |
| 59 | Low | D | The sorter key's disclosure bound left out the merchant text in rules. | D4.4 |
| 60 | Low | D | The key's text form was open, and one candidate breaks a double click. Lowercase hex is chosen. | ADR-0005 |
| 61 | Low | D | README called the design complete while the PRD had an empty section. Smaller wording, stale statements, and amendment lines across the records. | Each record |
| 62 | Low | I | "A second backend can be added" invited a speculative abstraction. | D10 |

## Risks accepted for version 1

These were raised, judged real, and left as they are. Each is recorded so that it is a choice and not an oversight.

- **An agent with a terminal has the owner's power.** Closed only by running the engine under a separate account, which stays on the roadmap. See D2.
- **No limit on requests per key.** The engine serves one machine, and access records no longer grow the database.
- **No single command reverts everything one key did.** The owner undoes batch by batch.
- **The owner's own key has no safe home.** It is an environment variable like any other key. Recorded as an open item in ADR-0016.
- **Another user on the same machine can take port 12507 while the server is stopped** and receive a key sent to it. The server refuses to start while the port is taken.
- **An answer through a client's dialog is trusted as far as the client is.** A client that answers by itself would approve. Only clients seen to show the dialog are listed.
- **A build agent may act on text in an issue the owner did not write.** The rule against it is guidance. The owner's approval of each pull request is the control. See R20.
- **Backups are not encrypted.** A synced backups folder gives its provider the full history and the bank tokens.
- **Certificates revoked on Linux are not detected.**
- **Plaid may change or end the Trial plan,** and its terms for personal use are not settled.
- **The name clashes with finance trademarks in Singapore and Vietnam.**

## Questions for the owner

These need the founder, because each changes the product or is a legal matter.

1. **File import in version 1.** It is kept, because the PRD lists it. It is also the only reason version 1 needs duplicate matching across sources. Moving it to the release after version 1 would remove two records' worth of work from the first version. Recommendation: keep it, built last.
2. **Approval by owner command.** Where the client has no dialog, the owner now types one command to approve a category change, instead of answering the agent in chat. Recommendation: accept, since these changes are rare and the old path let a model approve itself.
3. **Linux on a real machine in the first sprint.** Version 1 succeeds when it works for its first user. If that user is on a Mac, the Linux install test can wait. Recommendation: keep the Linux build in CI and the release, and test the install once.
4. **PRD section 3, detailed boundaries.** A draft now fills the empty section from the decisions above. It needs approval.
5. **Plaid's developer policy.** A written answer from Plaid is needed before the public release.
