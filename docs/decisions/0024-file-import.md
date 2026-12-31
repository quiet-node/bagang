# ADR-0024: File import

- **Status:** Accepted; by the decision of 2026-12-22 switched off in version one ([#324](https://github.com/quiet-node/bagang/issues/324)), except listing and closing accounts, and excluding an earlier import and undoing that
- **Date:** 2026-12-06
- **Amended:** 2026-12-08, the CSV command states the currency, which must be US dollars, and a negative number in a debit or credit column makes its row unreadable; both open items closed (readiness audit, finding DEP-01)
- **Amended:** 2026-12-09, the OFX and QFX parser is a small reader written in the project (decision 17); its open item closed (#37)
- **Amended:** 2026-12-09, the form of a CSV file and the date formats its command accepts (decision 18); the open item on date formats closed
- **Amended:** 2026-12-09, the bank's identifier in an OFX file is at most 255 bytes of printable ASCII, and an identifier that more than one transaction of a file carries makes each of them unreadable (decision 17, #37)
- **Amended:** 2026-12-11, the owner's undo of an exclusion is refused when it would count a purchase twice (decision 14, [ADR-0006](0006-duplicate-removal.md) decision 13, [#156](https://github.com/quiet-node/bagang/pull/156))
- **Amended:** 2026-12-11, a removed connection's links to posted transactions stay live, and its links to pending transactions end ([#155](https://github.com/quiet-node/bagang/issues/155))
- **Amended:** 2026-12-21, the owner's exclusion of an import is refused when it would leave a purchase a live source reports counted nowhere through a duplicate mark (decision 14, [ADR-0006](0006-duplicate-removal.md) decision 15, [#250](https://github.com/quiet-node/bagang/issues/250))
- **Amended:** 2026-12-22, by the owner's decision in chat on 2026-12-22 version one takes accounts and transactions only from Plaid: importing a file and creating an account by hand are to be switched off, and their code is kept ("Version one" below; decisions 13 and 16) ([#323](https://github.com/quiet-node/bagang/issues/323))
- **Amended:** 2026-12-23, by the owner's decision in chat on 2026-12-23 a closed account is reopened when a bank's account continues it, by the engine's rule or the owner's answer ([ADR-0013](0013-bank-client-and-connecting-a-bank.md) decision 5; decision 13) ([#376](https://github.com/quiet-node/bagang/issues/376))
- **Amended:** 2026-12-23, by the owner's decision in chat on 2026-12-23 the bank, through Plaid, is the one source of truth, so the owner's duplicate mark and its separation are removed, and an exclusion is no longer refused with `exclusion_leaves_uncounted` (decision 14) ([#371](https://github.com/quiet-node/bagang/issues/371))
- **Amended:** 2026-12-28, an import reads only a regular file of at most 64 MB (decision 19) ([#320](https://github.com/quiet-node/bagang/issues/320))
- **Amended:** 2026-12-31, the owner can close an account of a live connection that the bank's lists have left out for more than 24 hours (decision 13) ([#328](https://github.com/quiet-node/bagang/issues/328))

## Version one

Version one takes accounts and transactions only from Plaid, by the owner's decision in chat on 2026-12-22 ([#323](https://github.com/quiet-node/bagang/issues/323)).

- **Switched off ([#324](https://github.com/quiet-node/bagang/issues/324)).** Importing a file and creating an account by hand (decisions 1 to 12 and 17 to 19). Each of these commands is refused with the code `plaid_only`, and nothing is stored. The code is kept, and those decisions describe it for when it is switched on again.
- **Still in force.** Listing and closing accounts (decision 13), and excluding an earlier import and undoing that (decisions 14 and 16). An import made earlier stays counted until the owner excludes it.
- **Which account a purchase belongs to** is settled by [ADR-0013](0013-bank-client-and-connecting-a-bank.md) decision 5 and [ADR-0023](0023-data-model-and-money-rules.md) decision 1.

## Context

When this record was written, version 1 was to import bank files as well as read from Plaid ([PRD](../prd/product-requirements.md) section 6). A file downloaded from a bank is free, available at every bank, and the fallback if an aggregator becomes unavailable. The engine asks Plaid for 730 days of history, and some banks return less, so history older than that comes from files. The engine reads OFX and QFX files and CSV files.

The formats differ in what they carry. An OFX file carries the bank's identifier for each transaction and a defined sign ([ADR-0006](0006-duplicate-removal.md), [ADR-0023](0023-data-model-and-money-rules.md)). A CSV file carries no identifier and no account, and each bank lays out its columns, dates, and signs its own way.

Imported bank facts are frozen and never erased ([ADR-0003](0003-change-journal-and-undo.md)). A file imported into the wrong account therefore needs a remedy that removes nothing. Each file import is its own source and is matched against the transactions already held by amount and date ([ADR-0006](0006-duplicate-removal.md)). This record settles the formats, the import command, the accounts a file goes into, and how a wrong import is put right.

## Decision

1. **OFX and QFX come first, CSV second.** OFX and QFX files are read the same way. CSV support is built after OFX. File import as a whole is built after the Plaid path.
2. **Import is an owner command.** It runs on the owner socket and needs no key. It is never offered to agents, by the command-line tool or by MCP.
3. **Every import names its account.** The account must exist and must not be closed. It may be an account from a provider connection or one with no provider.
4. **OFX and QFX are mapped to the money rules at the edge.** The sign of each amount is reversed, because in these files positive means money entered the account. The date is `DTPOSTED`. The bank's identifier for each transaction is stored on its link to the import ([ADR-0023](0023-data-model-and-money-rules.md)).
5. **The CSV command states the layout, and the engine never guesses.** The command names the currency, the date column, the date format, the description column, and the amount in one of two ways: one amount column with its sign rule (positive means money left the account, or positive means money entered it), or separate debit and credit columns. A debit is stored as positive and a credit as negative. When any of these is missing, the command is refused. A CSV file names no currency, so the stated currency covers every row of the file. It must be `USD`, because only US dollars are stored ([ADR-0023](0023-data-model-and-money-rules.md) decision 25). Any other value refuses the file with the code `currency_not_usd`, and nothing is stored. A row with an amount in both or neither of the debit and credit columns cannot be read. A row with a negative number in a debit or credit column cannot be read either: the column already states the direction, and a minus sign there could mean either one.
6. **A file is one write transaction and one journal batch, all or nothing.** If any row cannot be read, the whole file is refused with the code `unreadable_rows`, nothing is stored, and the report names the rows.
7. **Amounts follow the money rules of ADR-0023.** Each amount is parsed from its decimal text, exactly. An amount with more than two decimal places makes its row unreadable. In an OFX or QFX file, a transaction that is not in US dollars is not stored and is counted as skipped. A CSV file is in the currency its command states (decision 5).
8. **Every transaction from a file is posted.**
9. **Each file import is its own source, matched as ADR-0006 sets out.** The report states how many transactions were added, how many were linked to transactions already held, and how many were skipped because they were not in US dollars.
10. **Bank text from a file is treated like bank text from the provider.** It is stored as received, and agents receive the cleaned copy ([ADR-0008](0008-untrusted-bank-text.md)).
11. **The parsers treat every file as untrusted input.** A file is either imported or refused with a report. No file, whatever it holds, ends the process. The parsers are covered by property tests that feed them arbitrary bytes ([ADR-0026](0026-test-strategy-and-engineering-standards.md)).

### Accounts for file import

12. **The owner can create an account with no provider.** The command names the account. Such an account receives transactions only from file import.
13. **The owner can list accounts and close an account.** An account that belongs to a provider connection cannot be closed while the connection exists, unless the bank's lists have left it out for more than 24 hours and the connection has no warning of its own. The close judges this as the status does, with the same reasons: no Plaid keys stored, a bank that needs a new sign-in, no successful sync in the last 24 hours, or a bank that Plaid has not reached for more than 48 hours each refuse it, because the list itself can then be old. Removing the connection closes its accounts. The removed connection is kept, and its links to posted transactions stay live until a live provider connection removes or corrects the transaction a link joins ([ADR-0013](0013-bank-client-and-connecting-a-bank.md) decision 13). A closed account keeps its history, and its transactions stay counted. It accepts no import. A closed account of a live connection is reopened when the bank's list names it again ([ADR-0013](0013-bank-client-and-connecting-a-bank.md) decision 8). A closed account is also reopened when a bank's account continues it, by the engine's rule or the owner's answer; the row then takes its purchases from the new feed ([ADR-0013](0013-bank-client-and-connecting-a-bank.md) decision 5). Closing an account is journaled, and the owner can undo it, unless a bank connection fed the account when it was closed and none does now, because the connection was removed or a correction moved the bank's account to another stored account: an open account would then get no purchases, and no warning would say so. The refusal says so, and that totals can be wrong after the same bank is connected again ([ADR-0013](0013-bank-client-and-connecting-a-bank.md) decision 5). No purchase leaves a total by it, because a closed account stays counted. Creating an account is journaled and is not undone; an account created by mistake is closed.

### Excluding an import

14. **The owner can exclude one import.** The command names the import, and the import is marked excluded. Its links are kept and are no longer live. A transaction is counted only while it has at least one live link to a source ([ADR-0023](0023-data-model-and-money-rules.md) decisions 5 and 29). A transaction that no other live source supplies is kept and stops being counted. A purchase that other live sources also supply, before or after the import, stays counted as often as the one of them that reports the most of it. The exclusion is one journaled batch, and the owner can undo it, unless including the import again would count a purchase twice that no link move counts once; that undo is refused with `undo_would_count_twice` and changes nothing ([ADR-0006](0006-duplicate-removal.md) decision 13). The exclusion also settles the purchases the import reports, so that none stays counted more often than the live source that reports the most of it; it is refused with `exclusion_would_count_twice`, and changes nothing, when the links of other imports prevent that ([ADR-0006](0006-duplicate-removal.md) decision 17).
15. **Withdrawn.** It said that a later source is never linked to an excluded transaction. A later source now links to a transaction that has no live link, as [ADR-0006](0006-duplicate-removal.md) matches it, and the transaction is counted again. Undoing an exclusion therefore never creates a duplicate. The number stays so that other records can still cite it.
16. **An import is not undone; it is excluded.** Undo restores old values, and an import has none to restore, because nothing is erased. An excluded import can be imported again into the right account as a new source, once importing is switched on again.

### The OFX and QFX parser

17. **OFX and QFX files are read by a small reader written in the project, with no new package.** It reads OFX 1, which is SGML and leaves a leaf element without an end tag, and OFX 2, which is XML, in one pass. It never recurses and caps how deeply elements nest, so no file can exhaust the stack (decision 11). It reads only what decisions 4 and 7 need, and refuses rather than guesses:
    - A file holds exactly one bank or credit card statement, because the import names one account. A file with none, with two, or cut short with an element still open, is refused.
    - The currency of a transaction is its `CURRENCY` aggregate when it has one, and the statement's `CURDEF` otherwise; `ORIGCURRENCY` means the amount was already converted to `CURDEF`. A transaction whose currency is unknown cannot be read.
    - The description is `NAME`, or `MEMO` when there is no `NAME`. Text that is not UTF-8 cannot be read; it is never decoded with a guessed encoding.
    - A field given twice in one transaction makes it unreadable.
    - The bank's identifier, `FITID`, is at most 255 bytes of printable ASCII, the limit OFX sets, because History shows it to agents; any other identifier makes its transaction unreadable. An identifier that more than one transaction of a file carries makes each of them unreadable, so the file is refused with `unreadable_rows`, whether their facts agree or not. Some banks build the identifier from the date and the amount, so two real purchases of $4.50 on one day can share one; taking them as one transaction would lose one without any error ([ADR-0006](0006-duplicate-removal.md) decision 6), and a file cannot change a transaction it already gave ([ADR-0003](0003-change-journal-and-undo.md) decision 3). The owner imports such a bank's files as CSV.

### Reading a CSV file

18. **A CSV file is read in one fixed form, and the command names its columns by their header.** The first line that is not blank is the header. Each column the command names is found there by its exact name; a header with no column of that name, or with two, refuses the file with `unreadable_rows`, naming the header's line. A UTF-8 byte order mark before the header is skipped, and so are blank lines. Each other line is one row, and a row with a different number of fields from the header cannot be read. Fields are separated by commas and may be quoted as RFC 4180 sets out, so a quoted field can hold commas and doubled quotes, but it closes on its own line. A quote anywhere else, or a line end inside quotes, makes its row unreadable, and reading goes on from the next line. A stray quote, such as an inch mark in a description, therefore never joins rows. The report names a row by its line in the file. Fields are read as they stand, with no trimming: the amount as plain decimal text (decision 7), and the description exactly as received, which must be UTF-8 text. The command names one of three date formats:

    | Format | Example | Rule |
    |---|---|---|
    | `YYYY-MM-DD` | `2026-12-09` | A four-digit year, a two-digit month, and a two-digit day |
    | `MM/DD/YYYY` | `12/09/2026` or `12/9/2026` | A month and a day of one or two digits, and a four-digit year |
    | `DD/MM/YYYY` | `09/12/2026` or `9/12/2026` | A day and a month of one or two digits, and a four-digit year |

    A date that does not exist, such as `2026-02-30`, makes its row unreadable. A two-digit year is not accepted, because its century would be a guess.

### The file an import reads

19. **An import reads only a regular file of at most 64 MB, which is 64,000,000 bytes.** A file that holds more is refused with the code `file_too_large`. Anything else than a regular file, such as a folder, a device, or a named pipe, is refused with `file_not_regular`. Nothing is stored in either case. A symbolic link is followed, and what it names is judged.
    - **The value.** It is a technical value. The heavy user of [ADR-0002](0002-sqlite-storage.md) has 300 transactions per account each month, so 72,000 in one account over 20 years. A sample row with every field that banks commonly fill takes 145 bytes in CSV, 283 in OFX 1, and 471 in an indented OFX 2 file. Those 72,000 transactions then take about 10, 20, and 34 MB. 64 MB leaves 888 bytes for each of them, nearly twice the largest sample. The whole file is held in memory while it is read, so the value is not set higher than this use needs.
    - **The read enforces it.** The read stops one byte after the maximum, so a file that grows while it is read is refused too. The size a file states is never trusted, and no memory is set aside for it.
    - **The open does not wait.** A named pipe that no program writes to would otherwise hold the import forever. The type is checked before the open, because opening a device can act on it, and again on the open file, because the path can name something else by then.

## Alternatives considered

- **An OFX package from crates.io** (checked on 2026-12-09). `ofxy` is GPL-3.0-or-later, which [ADR-0020](0020-code-layout-and-rust-tools.md) decision 4 does not allow. `ofx-rs` (MIT, first released 2026-03-19) and `ofx-kit` (MIT, first released 2026-11-06) have two releases each and bring `rust_decimal`, `time`, and `quick-xml`: a decimal type beside the engine's one cents type ([ADR-0023](0023-data-model-and-money-rules.md) decision 26), a second date library beside jiff, and an XML reader. The engine needs five fields of one aggregate, so its own reader is smaller to check than any of them.
- **CSV first.** Every bank offers it, but it carries no identifier and no defined sign, so it is the harder format to get right.
- **Guessing the CSV layout.** Banks lay out their files differently. A wrong guess about the sign flips every amount of a file without any error. Stating the layout on the command turns a wrong layout into a refusal or a visible mistake.
- **Skipping rows that cannot be read and importing the rest.** A transaction would be lost without notice.
- **Saving a large file in small batches.** An interrupted import would leave part of the file in, and the owner could not tell which part. One transaction per file keeps the result whole. The word "batch" means only a journal batch.
- **Treating every CSV file as US dollars.** Accounts hold US dollars only, but a file exported in another currency would then be stored as dollars without any error. Stating the currency turns that mistake into a refusal.
- **Reading a negative number in a debit or credit column by its sign.** Some banks write every debit as a negative number, meaning money left the account; others write a refund as a negative debit, meaning money entered it. Either reading is a guess that can flip an amount without any error.
- **Naming CSV columns by position.** A bank that adds or moves a column would shift every value read from the file without any error. A column named by its header is either found or refused.
- **A quoted field that holds a line end, as RFC 4180 allows.** One stray quote, paired with a later one such as an inch mark, would join the rows between them into one row that looks valid, and their amounts would be lost without any error. Bank files rarely break a description across lines.
- **A two-digit year, or a date format the command spells out freely.** A two-digit year leaves the century to a guess, and a free format string can name a format that reads some dates wrongly. Three named formats cover the files of US banks.
- **Reading the account from the file.** A CSV file names none, and one rule for both formats is simpler.
- **Import as an agent operation.** Imported bank facts are frozen and never erased, so an agent misled into importing a wrong file would add facts the owner can only exclude. Agents cannot reach imports ([ADR-0008](0008-untrusted-bank-text.md) decision 1).
- **Closing an account that a provider connection still feeds.** The provider would keep sending its transactions. Skipping them would lose them, because a sync covers the whole connection and moves its bookmark past a skipped transaction. Storing them would leave a closed account that still changes. The connection is removed first, and removing it closes its accounts. An account that the bank's lists have left out for more than 24 hours is the exception (decision 13): the bank shares it no longer, and when a later list names it, the engine opens it again.
- **Deleting the transactions of a wrong import.** It would break the rule that nothing is erased. Exclusion has the same effect on every total and can be undone.
- **Adding a later source as a new transaction when it matches an excluded one.** Undoing the exclusion would then leave a visible duplicate. Linking the later source keeps one copy of the transaction, whatever the order of exclusion, later source, and undo.

## Consequences

- The owner downloads a history larger than 64 MB as shorter periods and imports each file.
- The owner states the CSV layout of each bank once per command. A mistake in the layout shows as a refusal or as amounts with the wrong sign, which exclusion repairs.
- One bad row blocks the whole file until the file is fixed.
- A bank file with a line end inside a quoted field is refused, and the owner edits it.
- A bank file whose rows have more fields than its header, whose amounts carry a currency sign or a thousands separator, or whose dates have a two-digit year is refused, and the owner edits it before importing it.
- A bank file whose debit or credit column holds negative numbers is refused, and the owner edits it before importing it.
- Two files that overlap, or a file and a provider sync, are matched by amount and date. When they report different dates, a visible duplicate results, and both are counted until a source corrects its report or the owner excludes the import ([ADR-0006](0006-duplicate-removal.md) decision 9).
- An excluded import stays in the database. Its size is small next to the transactions.
- Matching across sources joins an earlier file import with a bank connection, and the old and the new feed of one account row ([ADR-0023](0023-data-model-and-money-rules.md) decision 1).

## Open items

- Whether the bank's identifier in an OFX file is used to recognize a transaction already imported from an earlier file of the same account. Identifiers are matched within one source today, so a second file is matched by amount and date.
