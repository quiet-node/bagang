# ADR-0025: Operation contract

- **Status:** Accepted
- **Date:** 2026-12-06
- **Amended:** 2026-12-06, how an error is returned on each channel, where codes are defined, how they are kept stable, and what an error logs (build-readiness audit)
- **Amended:** 2026-12-08, undo of a rule's category after a correction or a merge reaches the transactions the rule classified later (readiness audit, finding U1)
- **Amended:** 2026-12-08, an undo that would restore a category merged away since is refused with `category_merged` (readiness audit, finding U1)
- **Amended:** 2026-12-09, the filters, order, and base set of find transactions, and what accounts and sync status shows (issue #36, which closes the open item)
- **Amended:** 2026-12-11, the time filter of history (issue #35)
- **Amended:** 2026-12-11, an owner command that writes a batch answers with it; the owner's undo of an approved category change and the code `undo_would_count_twice` (issues #18 and #35)
- **Amended:** 2026-12-11, each history entry names the batch that undid its batch in `undone_by`; the code `old_name_taken` (review of #158)
- **Amended:** 2026-12-11, the code `category_holds_merge`, the owner's undo of a change of kind of a category merged away since accepted, and a transaction left as changed since never refuses an undo with `category_merged` (issue #159)
- **Amended:** 2026-12-12, the owner's undo of a change of kind of a category merged away since waits, like any change of kind, until no category is merged into it, and undoing the merges gives each transaction back the category it held before them (issue #159)
- **Amended:** 2026-12-12, history lists a batch that wrote no entry as one row, and its cursor names an entry or such a batch ([#35](https://github.com/quiet-node/bagang/issues/35))
- **Amended:** 2026-12-15, the owner command that separates two purchases a duplicate mark joined, and the owner's undo of it ([ADR-0006](0006-duplicate-removal.md) decision 9, [#184](https://github.com/quiet-node/bagang/issues/184))
- **Amended:** 2026-12-20, the owner's undo of a separation refused with `undo_kept_not_counted` while the transaction its restored mark keeps is not counted, and the separation refused with `separation_would_count_twice` while it would count a purchase more often than a source reports it ([ADR-0006](0006-duplicate-removal.md) decision 9, [#184](https://github.com/quiet-node/bagang/issues/184))
- **Amended:** 2026-12-21, the owner reads accounts and sync status on the owner socket with no key ([#191](https://github.com/quiet-node/bagang/issues/191))
- **Amended:** 2026-12-21, accounts and sync status lists the refused Plaid transactions still open, per connection and reason, with a warning (decision 27, [ADR-0023](0023-data-model-and-money-rules.md) decision 36, [#257](https://github.com/quiet-node/bagang/issues/257))
- **Amended:** 2026-12-22, by the owner's decision in chat on 2026-12-22 version one takes accounts and transactions only from Plaid: owner commands to answer about a held account and to take an answer back, held accounts in the status, no single total while anything is held, and importing a file and creating an account by hand to be switched off once [#324](https://github.com/quiet-node/bagang/issues/324) is built ([ADR-0013](0013-bank-client-and-connecting-a-bank.md) decision 5, [ADR-0023](0023-data-model-and-money-rules.md) decision 1; decisions 1, 3, 4, 20 and 27) ([#323](https://github.com/quiet-node/bagang/issues/323))
- **Amended:** 2026-12-22, accounts and sync status carries the time a bank consent ends and a warning 14 days before it (issue #271)
- **Amended:** 2026-12-23, by the owner's decision in chat on 2026-12-23 the owner commands about held accounts and replaced feeds are replaced by one command that answers or corrects which stored account a bank's account belongs to, no answer splits a total into held amounts or possible doubles, `bagang undo` does not undo a batch of that command, and accounts and sync status names each bank that waits for an answer (decisions 1, 3, 4, 20 and 27) ([#376](https://github.com/quiet-node/bagang/issues/376))
- **Amended:** 2026-12-23, by the owner's decision in chat on 2026-12-23 the bank, through Plaid, is the one source of truth, so the owner's duplicate mark and its separation are removed, with their refusals, and find no longer returns the transaction a transaction duplicates (decisions 1, 3, 4, 20 and 24) ([#371](https://github.com/quiet-node/bagang/issues/371))
- **Amended:** 2026-12-23, the overview names each bank that is still loading its history and warns that the totals can still be too low (decision 1) ([#400](https://github.com/quiet-node/bagang/issues/400))
- **Amended:** 2026-12-24, by the owner's decision in chat on 2026-12-24 the overview names each connected bank that is no longer read and warns that the totals can be too low, accounts and sync status carries the same warning, and a restore says when the Plaid keys are missing (decisions 1, 3 and 27) ([#415](https://github.com/quiet-node/bagang/issues/415))

## Context

Agents reach the engine in two ways that expose the same operations: the command-line tool and MCP ([product requirements](../prd/product-requirements.md), section 5). The owner reaches it through owner commands on a Unix socket ([ADR-0010](0010-process-architecture.md)). The rules on each operation come from several records: the kinds of key ([ADR-0005](0005-agent-keys.md)), undo ([ADR-0003](0003-change-journal-and-undo.md)), classification ([ADR-0004](0004-rule-based-classification.md)), bank text ([ADR-0008](0008-untrusted-bank-text.md)), and approval of category changes ([ADR-0009](0009-owner-approval-for-category-changes.md)).

Without one list, each interface would carry its own copy of those rules, and a rule could be enforced on one path and missed on the other. No list had a page limit, so the first import could fill an agent's context. Preview was promised for every change and was never defined. A client on the MCP revision dated 2026-07-28 sends a request again after a broken stream ([ADR-0012](0012-mcp-library.md)), so every agent write must be safe to repeat.

This record lists every operation once and sets the rules that hold for all of them.

## Decision

### Operations and keys

1. **Ten agent operations, each with the kinds of key that may use it.**

   | Operation | What it does | Read-only key | Sorter key | Full key |
   |---|---|---|---|---|
   | Overview | For a period: spending per category, income, transfers (total and count), pending (total and count), and uncategorized (total and count). On every page, each connected bank whose history is not complete, by the identifier of its connection, with whether its last sync failed and a warning that the totals can still be too low. Also on every page, each connected bank with a complete history that is no longer read, by the identifier of its connection, with its last successful sync and a warning that says why and that the totals can be too low ([ADR-0004](0004-rule-based-classification.md) decision 8). | Yes | No | Yes |
   | Find transactions | Search and list transactions. | Yes | No | Yes |
   | Work queue | Transactions that have no category and have at least one live link ([ADR-0023](0023-data-model-and-money-rules.md) decision 29). | Yes | Yes | Yes |
   | Categories and rules | Lists categories and rules, explains a transaction's category, and shows the state of category requests. | Yes | Lists only; cannot explain a transaction's category | Yes |
   | History | The change journal, filterable by time and by agent. | Yes | No | Yes |
   | Accounts and sync status | Each account with its last successful update, any connection error and a warning when its bank is no longer read, each bank that waits for an answer about an account, whether the first import is still running, the refused bank transactions still open, and the time of the last backup and whether it failed. | Yes | No | Yes |
   | Classify | Assigns categories to transactions in the work queue. | No | Spending and income categories only | Yes |
   | Correct | Changes the category of a transaction that already has one, or the category of a rule. It never changes the category list. | No | No | Yes |
   | Edit categories | Requests to create, rename, or merge a category, or to change its kind. | No | No | Yes |
   | Undo | Reverses one batch made by an agent change operation. | No | No | Yes |

2. **No key of any kind approves a category request.** An approval reaches the engine in two ways only: the client's own dialog, where the client supports MCP elicitation, or an owner command ([ADR-0009](0009-owner-approval-for-category-changes.md)).
<<<<<<< HEAD
3. **Owner commands travel on the Unix socket only and need no key.** They are: status; create, list, and remove keys; connect a bank, repair a connection, and remove a connection; list and close accounts; list the accounts a connected bank reports, and answer or correct which stored account each belongs to (`bagang bank accounts <connection>`, [ADR-0013](0013-bank-client-and-connecting-a-bank.md) decision 5, built by [#329](https://github.com/quiet-node/bagang/issues/329) and [#375](https://github.com/quiet-node/bagang/issues/375)); read accounts and sync status, the same answer a read-only key reads, so the owner checks each bank sync with no key; exclude an earlier import; list, approve, and decline category requests; back up; restore; and undo of an owner batch where its record allows it. The HTTP listener does not offer them. Creating an account by hand and importing a bank file are switched off in version one and refused with `plaid_only` ([#324](https://github.com/quiet-node/bagang/issues/324), [ADR-0024](0024-file-import.md)).
=======
3. **Owner commands travel on the Unix socket only and need no key.** They are: status; create, list, and remove keys; connect a bank, repair a connection, and remove a connection; list and close accounts; list the accounts a connected bank reports, and answer or correct which stored account each belongs to (working name `bagang bank accounts <bank>`, [ADR-0013](0013-bank-client-and-connecting-a-bank.md) decision 5, built by [#329](https://github.com/quiet-node/bagang/issues/329) and [#375](https://github.com/quiet-node/bagang/issues/375)); read accounts and sync status, the same answer a read-only key reads, so the owner checks each bank sync with no key; exclude an earlier import; list, approve, and decline category requests; back up; restore, whose answer says so (`bank_keys_warning`) when the restored database holds a connected bank and no Plaid keys are stored; and undo of an owner batch where its record allows it. The HTTP listener does not offer them. Creating an account by hand and importing a bank file are switched off in version one and refused with `plaid_only` ([#324](https://github.com/quiet-node/bagang/issues/324), [ADR-0024](0024-file-import.md)).
>>>>>>> origin/main
4. **Totals use the counted set.** Every total counts only transactions that are posted and have at least one live link to a source, as [ADR-0023](0023-data-model-and-money-rules.md) decision 5 defines a live link. The overview's pending line is the one exception: it totals and counts the pending transactions that have at least one live link ([ADR-0023](0023-data-model-and-money-rules.md) decision 29). An amount is an `i64` count of cents, and positive means money left the account.

### One function per operation

5. **Each operation is one function in the engine, and the authorization check lives inside it.** The function receives the caller, an agent key of a given kind or the owner, and refuses the call when the table above does not allow it. Nothing outside the function decides whether a caller may run it.
6. **The command-line route and the MCP tool are thin adapters.** Each one reads the request, calls the function, and writes its answer. Neither holds a rule of its own. An owner command is an adapter of the same kind on the owner router.

### Response envelope

7. **Every answer is a success or an error.** A success carries `"ok": true` and the result in `data`. An error carries `"ok": false` and an `error` with three fields: `code`, `message`, and `hint`. MCP returns an `ok:false` envelope as a tool result with `isError: true`; JSON-RPC errors are only for protocol failures. HTTP returns 200 for ok and one status per code from a single function. The command-line tool prints the envelope and exits 0 on ok, 1 on an engine error, 2 on a usage error (the argument parser's own code), and 3 when it cannot reach the engine. On a usage error the argument parser prints its own message to standard error and no envelope is printed.
8. **The code is stable.** It is a short word, such as `already_undone`, that does not change between versions, so an agent can act on it. The message states what went wrong. The hint states how to correct it. All codes come from one `code()` match in `ops`, and a released code is never renamed. Codes are lower snake_case strings, and one test asserts the full sorted list of codes so a rename or removal shows in the diff. An unexpected storage, IO or Plaid failure answers with code `internal` and no source text, and the source is logged, within the limits of [ADR-0007](0007-secret-storage.md) decision 6. A Plaid rejection the engine expects, such as keys that Plaid refuses or a connection that needs repair, answers with its own stable code, so the owner can tell wrong keys from an outage ([ADR-0007](0007-secret-storage.md) decisions 1 and 3). The logged source never holds bank text ([ADR-0008](0008-untrusted-bank-text.md)): an error that quotes its input is logged without the quoted value.
9. **Bank text appears only in one labeled field, `bank_text`.** It is the cleaned copy, cut at 200 characters ([ADR-0008](0008-untrusted-bank-text.md)). An error, a message, or a hint never contains bank text and names a transaction by its identifier.

### Limits

10. **Every list returns at most 50 items, with a cursor and a total.** The cursor names the place where the next page starts. The total is the number of items the whole list holds.
11. **One classify call carries at most 50 transactions.**
12. **A request is at most 1 MiB.** A larger request is refused before it reaches the operation.
13. **A category request is waiting, approved, declined, or lapsed.** Decline in the client's dialog ends the request. Cancel, or no answer, leaves it waiting, and the owner can still approve or decline it by command. A request still waiting after 7 days lapses. The categories and rules operation shows the state.

### Preview

14. **Every agent change operation accepts a preview flag.** With the flag, the change runs inside a transaction that is rolled back. The answer shows what would change, in the same form as the real answer. Nothing is saved, no journal entry is written, no category request is held, and the owner is not asked. Owner commands do not take the flag.

### Repeating a write

15. **Every agent write is safe to repeat, each by its own rule.**
    - **Classify** skips each transaction that already has a category and reports it. A rule asked for with a skipped transaction is skipped with it and reported, not refused.
    - **Correct** states the category it expects to replace. It is refused when the current one differs.
    - **Undo** names a batch. A batch that has already been undone is refused, with the identifier of the batch that undid it.
    - **Edit categories** refuses a second identical request while one is waiting, and returns the identifier of the waiting request.
16. **The time limit on a request is 30 seconds.** It bounds the engine's handling of one request. Waiting for an answer in a client's dialog is not bounded by it: the held request waits, up to its 7 days. A request whose time limit passes still runs to completion. The error says that the outcome is unknown and that sending the request again is safe.

### Undo

17. **Agent undo accepts only a batch made by an agent change operation:** classify, correct, or an earlier agent undo.
18. **Undo names one batch by its identifier.** It never means "the last batch".
19. **A batch made by a provider sync is never undone, by anyone.** Bank facts stay frozen.
20. **A batch made on the owner channel, or the batch that applies an approved category change, is undone only by an owner command,** and only where the record for that command says it can. An approved category change is an owner batch whichever path approved it, the client's dialog or an owner command, because the approval is the owner's act ([ADR-0009](0009-owner-approval-for-category-changes.md) decision 5). Key creation, key removal, restore, and connecting, repairing, or removing a connection cannot be undone. A key created by mistake is removed by the owner. The owner undo command undoes an excluded import, a closed account, and an approved rename, merge, or change of kind; an approved creation is not undone, and a category created by mistake is merged into another. A batch of the command that says which stored account a bank's account belongs to (decision 3, built by [#329](https://github.com/quiet-node/bagang/issues/329)) is not undone by `bagang undo`: the refusal names that command, because running it again with the earlier account is the way back ([ADR-0013](0013-bank-client-and-connecting-a-bank.md) decision 5). Each owner command that writes a batch the owner undo command accepts answers with that batch's identifier in `data`, so the owner names it without reading history. An owner undo that would count a purchase twice is refused with `undo_would_count_twice`, and nothing changes ([ADR-0006](0006-duplicate-removal.md) decision 13). The owner's undo of a rename whose old name another category took since is refused with `old_name_taken` ([ADR-0009](0009-owner-approval-for-category-changes.md) decision 5). A change of kind, its approval, and the owner's undo of an approved change of kind are refused with `category_holds_merge` while another category is merged into the category, naming the batch of that merge, with the hint `nothing changed; the owner undoes the merge first, with bagang undo <merge batch> --owner, and then this can be sent again` ([ADR-0009](0009-owner-approval-for-category-changes.md) decisions 5 and 7). The owner's undo of an approved change of kind of a category merged into another since is accepted once no category is merged into it, and moves no transaction: the merged category holds none, and undoing the merges gives each transaction back the category it held before them ([ADR-0009](0009-owner-approval-for-category-changes.md) decision 7).
21. **An undo that would change the category list is a category change.** An agent key cannot perform it.
22. **Undoing a batch that created a rule returns to the work queue every transaction whose current category was set by that rule.** Its cost follows the number of those transactions, not the size of the batch. An undo that restores the category of a rule, after a correction or a merge, gives every transaction whose current category was set by that rule the restored category, in the undo batch, including one the rule classified after the batch. A transaction whose category was changed directly since is left as it is. An undo that would restore a category merged into another since is refused with `category_merged`, naming the batch of that merge; a transaction left as changed since is reported and never refuses it ([ADR-0003](0003-change-journal-and-undo.md) decision 5).

### Explaining a category

23. **Only a read-only or full key can ask why a transaction has its category.** A sorter key lists categories and rules and is refused an explanation, so its disclosure stays the work queue and the merchant text in rules ([ADR-0008](0008-untrusted-bank-text.md) decision 7). The explanation carries none of the transaction's own facts. It names the transaction by its identifier and returns its category, the rule that set it with the rule's merchant text in `bank_text` or the batch of the direct change that set it, and who set it and when. It never returns the transaction's bank text, amount, date, or account.

### Find transactions and accounts and sync status

24. **Find transactions lists every stored transaction and says which are counted.** Pending transactions and transactions with no live link are listed too, so an agent can find any transaction it was told about. Each item carries its identifier, account, amount in cents, posted date, authorized date, state, category, whether it is in the counted set ([ADR-0023](0023-data-model-and-money-rules.md) decision 29, read from the one predicate), and its description in `bank_text`. A total is never summed from this list; the overview gives totals.
25. **Its filters are optional, and every filter that is set must match.**
    - `account`: one account, by identifier.
    - `category`: one category, by identifier.
    - `state`: `pending` or `posted`.
    - `from` and `to`: the posted date, YYYY-MM-DD, both included.
    - `min_amount` and `max_amount`: the amount in signed cents, both included. Positive is money that left the account, so `max_amount: -1` finds money that came in.
    - `text`: text the description holds, matched against the text as received and ignoring the case of ASCII letters. It is a plain substring: no character is a wildcard.
    - `counted`: `true` for the transactions in the counted set, `false` for the rest.

    A filter value that is not of its form, such as a date that is not YYYY-MM-DD or an amount with a decimal point, is refused with `invalid_request`, and the error and the log never repeat it.
26. **Find transactions lists the newest posted date first, and then the newest stored transaction.** The cursor is the identifier of the first transaction of the next page, and the next page starts at that transaction's place in this order, so a transaction stored between two pages is not repeated. One stored with a posted date newer than the cursor's, or the same posted date, sorts before the cursor and is not listed in that pass; the total counts it. The total counts every transaction the filters match.
27. **Accounts and sync status lists every account, closed ones included, in the order made.** Each account carries its identifier, name, institution, last four digits, and whether it is closed. An account of a provider connection also carries the connection's identifier, its last successful update, its current error in words that name no secret, whether its initial import is still running (the provider has not yet reported the whole history and the connection is not removed), whether it needs the owner to sign in again (`needs_repair`, set while the engine has recorded a need for repair that no finished repair or successful update has cleared, and never on a removed connection), a warning in words (`not_updating_warning`) while the bank is no longer read, for the reasons and by the one judgement of [ADR-0004](0004-rule-based-classification.md) decision 8, which names `bagang bank keys` when no Plaid keys are stored and which a removed connection never carries, when the bank's consent for it ends when the bank gives one (`consent_expires_at`), a warning in words (`consent_warning`) when that consent ends within 14 days or has ended, which a removed connection never carries, and when it was removed. The answer also lists, for each provider connection and reason, the count of refused transactions still open with a plain warning that they are not counted, and no identifier, amount, or date of one ([ADR-0023](0023-data-model-and-money-rules.md) decision 36). It names each bank that waits for an answer about an account, since when, with the command that answers (built by [#375](https://github.com/quiet-node/bagang/issues/375)). After a repair it also names each known open account the bank no longer shares, since when, with the repair command (built by [#328](https://github.com/quiet-node/bagang/issues/328); [ADR-0013](0013-bank-client-and-connecting-a-bank.md) decision 6). An agent sees both, and can neither answer nor correct. It gives the time of the last backup that passed its check and the last backup failure with its time and reason. It carries no transaction text. An account's name, institution, and last four digits are account fields: for a connected account they come from Plaid's answer about the connection, and the name is cleaned and cut to 40 characters before it is stored or shown. They are still text from outside the engine. An agent is told that they are data ([ADR-0008](0008-untrusted-bank-text.md) decisions 4 and 5).

### History

28. **History filters by time with `from` and `to`, `from` included and `to` excluded.** Each is an instant in UTC, written in the exact form an entry's `at` takes: YYYY-MM-DDTHH:MM:SSZ, with a dot and 1 to 3 digits of a second when it has a fraction, such as `2026-03-01T00:00:00.5Z`. An entry is listed when its batch was made at or after `from` and before `to`. Either may be given alone, and both combine with `agent`. A value that is not of this form, such as one with another offset or with more than 3 decimal places of a second, is refused with `invalid_request`, and the error and the log never repeat it. A range whose `to` is not after its `from`, equal or reversed, lists nothing, with a total of 0. Find transactions and the overview take posted dates, both included; history takes instants, where a range that includes `from` and excludes `to` lets two adjacent windows meet without sharing an entry.

29. **Each history entry names the batch that undid its batch.** An entry carries `undone_by`, the identifier of the batch that undid the entry's batch, or null when none did, so a batch that was applied and then undone, such as an approved category change the owner undid, reads as both ([ADR-0003](0003-change-journal-and-undo.md) decision 5).

30. **History lists a batch that wrote no entry as one row.** An undo saved with no entry, because the undos that stand had already given its rule the category ([ADR-0003](0003-change-journal-and-undo.md) decision 5), and an undo of it, are each one row with the batch's identifier, time, actor, agent, operation, and `undone_by`, and a null `id`, `record`, `field`, `old`, and `new`, so the batch they undid reads as undone and, after the undo of its undo, as applied again. Rows are listed newest first by batch and then by entry, the order of the entries' identifiers, and the agent and time filters keep such a row as they keep the entries of its batch. The total counts it once. The cursor names the row where the next page starts: `{"entry": 12}` for an entry, or `{"batch": 7}` for a batch with no entry, so a page can end between two such batches without skipping or repeating a row.

## Alternatives considered

- **A separate implementation for each interface.** Each would be short, but every rule would be written twice, and a rule fixed on one path could stay broken on the other. The command-line tool is the primary interface and MCP the second, so a gap would sit on whichever path was tested less.
- **A general idempotency key.** The caller would send a key with each write, and the engine would store it with the result and replay the result on a repeat. That is more machinery than the four writes need, since each is already safe to repeat by its own rule.
- **Cursors that are offsets.** A page that starts at item 51 skips or repeats items when a sync adds transactions between two pages. A cursor that names the last item returned does not.

## Consequences

- An authorization rule lives in one place, and a test can check the whole table ([ADR-0026](0026-test-strategy-and-engineering-standards.md)).
- Adding an operation means one function, a row in the table, and two adapters.
- An agent reads a long list in pages and can tell from the total how much remains.
- A preview takes the write lock for the time of the change, like the change itself ([ADR-0011](0011-database-access.md)).
- An agent that corrects a transaction must read its current category first.

## Open items

None.
