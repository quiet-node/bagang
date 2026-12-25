# Design of #375: one rule for a bank account the engine does not know

Version 2, 2026-12-24: fitted to #412 at 4397d1c6a78c2375c3a9196a927c6745cc413892 on main 3a93cf873e087b6dfdf9cdaeca68c8119197cf68. The code, the tests and the records are in `draft-on-0a57384.patch`, a later merge of the same draft. Nothing was compiled. Version 3 of the same day adds the two fixes of the second design review (below) and the #412 change of `withdraw` and `History::close` that was not committed yet.

## Words

- Feed: the pair (connection, provider account identifier). An account row names at most one feed.
- Unknown: an identifier in the bank's list of a live connection that no account row names for that connection.
- Unsupplied: an account row of this bank that no live connection reports any more. Precisely, one SQL statement selects rows of the same bank whose feed is: a removed connection's; or this connection's, with an identifier the list does not name; or none, when the row still has a live link. A row with no feed and no live link is an abandoned row left by a correction of #329 and is never offered.
- Rows named by another live connection are supplied.
- Same bank (`of_bank`): the row names this connection, or every connection that ever reported the row has the institution identifier of this connection, in the same environment (`accounts_of_bank` of #412, read from the journal). A bank name decides nothing. A connection without an institution identifier finds only rows that name it.
- One loader (`stored_accounts`) and one predicate for "same bank" and "supplied" serve the rule, the choices, the answers and the corrections.

## The rule (one function, new file `storage/sync/rule.rs`)

`decide(unknown, unsupplied) -> per unknown account: Continues(AccountId) | New | Asks(Vec<Account>)`

1. An unknown account and an unsupplied account with the same, non-empty last digits, when no other unknown and no other unsupplied account has those digits: Continues.
2. Take the continued accounts out of the unsupplied ones.
3. Nothing unsupplied left: every other unknown account is New. Otherwise every other unknown account Asks, with the remaining unsupplied accounts as choices.

It decides for every unknown identifier of the list, not only for those that the update names. Names and Plaid identifiers decide nothing.

## Writing a decision

- Continues: `set_feed(account, Some(feed), closed = false)` and the new last digits (also when the bank sends none), each field journaled. The journal entry `bank_account` of #412 is written too, so a continued account has its answer on record like a corrected one. Categories and posted purchases are not touched.
- New: `connected_account`, the journaled insert that a connect uses today.
- In every update, answer and correction: the live links to pending purchases under an identifier that no account row names any more are ended, as the last step (a pending is in no total, so its place after the copies are settled changes nothing), because the replaced identifier can send pendings in the same update.
- Who decided: the batch actor is the engine in a sync. An owner batch (connect, answers) can hold both kinds, so each account in it that the rule placed without a question gets a journal field `decided_by` with the value `engine`. The others are the owner's, as the batch says.

## Connect

`questions()` calls the rule instead of `closed_matches`. No question: `settle` finishes at once. Otherwise the connect command asks, as today. `finish_connect` takes the bank's list and the owner's answers and runs the rule and `fit` inside its transaction, by the same function (`place_unknown`) as a sync and `answer_accounts`; answers that no longer fit are refused, nothing is stored and the sign-in stays answering. The command tells the owner before the sign-in to select every account.

## Sync

1. `connections_to_poll` also returns the identifiers that the connection's account rows name.
2. The poll fetches the changes. When an added or modified purchase names an identifier outside that set, it reads the bank's account list, before anything is stored. A failed read is a failed sync: nothing stored, bookmark kept, shown, tried again after 15 minutes.
3. `apply_changes`, in its one transaction: decide with the list; write the decisions; apply the update. `account_of` finds the row that names the identifier, or else the account the journal holds for the feed (`Placements`, `storage/sync/placements.rs`). So a purchase under a replaced identifier reaches its account in the same update, in an update that waited for an answer, and later.
4. An account that must be asked: the transaction is rolled back with an error whose text says that the bank waits for an answer and names `bagang bank accounts <connection>`. It takes the path of a failed sync: `last_error`, `last_failed_at`, bookmark kept, tried every 15 minutes, other banks go on. No state of its own is stored, so a question that goes away needs no clean-up.
5. An identifier that no list names and that no row ever held: that purchase is refused as `unknown_account` and shown, as today.
6. The list decides nothing about identifiers that it names and the rows know.

## The command `bagang bank accounts <connection>`

- `ops::bank_accounts` reads the list for a live connection and returns the decided accounts of #329 and `waiting`, the same questions a connect asks. When the list cannot be read it says so and shows the rest.
- `ops::answer_accounts` takes all answers of the bank at once, in the same form as a connect, so the owner's first answer can never turn the second question into an automatic decision. It reads the list, then in one owner batch: runs the rule again, checks that the answers fit the questions exactly (`fit`, the function a connect uses), writes every decision, ends the pendings of replaced identifiers, clears `last_failed_at`, and makes the poll due. Answers that no longer fit are refused with the released code `sign_in_answers_invalid` and change nothing.
- `ops::correct_account` stays the correction of #329, for a decision of the engine or of the owner. It now also reads the list, only to allow a target on this live connection whose identifier the list no longer names. When the list cannot be read, it behaves as #329 does. The target takes the digits the bank reports for the feed; the account that loses the feed gets back the digits it had before that feed, from the journal.

## Crash points

| Stop | What is left |
|---|---|
| after the changes were fetched, before the list | nothing stored, old bookmark |
| after the list, before the commit | nothing stored, old bookmark |
| after the commit | accounts, links, purchases and bookmark, all together |
| after an answer's commit, before the sync | the answer, pendings ended, poll due; the next poll reads from the kept bookmark |
| connect: token exchanged, question open | as today: nothing stored of the accounts |

## Known limits, to be written in the record

- A bank for which Plaid sends no institution identifier always looks like another bank: its accounts are new when it is connected again, without a question, and the command of #329 cannot join them. ADR-0013 accepts this as a known gap. Main, before #375, asks in that case when the bank name and the last digits are equal, so one purchase of 20,000.00 can be counted as 40,000.00 where main can count 20,000.00.
- A purchase that the replaced identifier withdraws in the very update that replaces it, and that a removed connection also reported, stays counted through the removed connection.
- An answer that lands while a poll of the same bank is running can wait up to 15 minutes.
- After a bank gives an account a new identifier, a new purchase with the same amount and date as an old one is taken for the old one until the bank sends the old one too; if the bank cancels the new one before that, the old one is missing as well (`histories/part15.txt`). ADR-0006 records it already for a bank that never sends the old one again. Fixed histories: `histories/part12.txt`. The merge waits for the owner's yes.
- Two equal purchases of a removed bank that once shared one stored transaction, because the bank replaced an identifier and took it back, count as one after a move: 5.00 for 10.00. Same on `main`, where nothing replaces an identifier on a live connection. Heals when the bank sends both; a file repairs it (`histories/part15.txt`, X1 and X2). Ticket #432 leaves it as a named limit. The merge waits for the owner's yes.

## First design review: four proven holes, all fixed above

1. Purchases of a replaced identifier in a kept or later update were refused (20,012.50 for 20,042.50): `account_of` falls back to the account of the feed (first the newest link, since version 3 the journal).
2. The correction knew a bank by name only: one predicate for all.
3. A correction to an account that names a dropped identifier would lose the feed: "supplied" is computed once, from the list.
4. The second of two questions could vanish after the first answer (20,005.00 for 20,010.00): all answers in one batch.

## What changed for #412

- `place_unknown` writes the journal entry `bank_account` for each account it continues.
- `of_bank` replaces the predicate by identifier or name. `questions` stores the institution identifier that the bank's list names (`name_held_institution`) before it asks, so a sign-in whose result named no bank is still matched when the list names it.
- `correct_account` ends the pendings of a replaced identifier only when the account named the feed and the target was not reported by a live connection.
- New red-first race test: `a_connect_stored_after_a_correction_goes_on_in_the_account_that_holds_the_purchases` in `storage/sync/tests/rule.rs`.

## Second design review: two proven holes, fixed in version 3

The account and the age of a feed come from one place, the journal (`Placements`), for a sync and for the correction of #329.

1. **F1.** The bank goes back to an identifier it had replaced. A (1111) holds 100.00 from P1; P2 replaces P1 and reports the same 100.00; P1 replaces P2 and changes it to 120.00. Expected 120.00; version 2 gave 220.00, main 120.00. With a withdrawal in place of the change: expected 0.00, version 2 gave 100.00. The age of a feed was its first link. Now a feed that a row begins to name again is the newest from that moment, also through an owner's answer. The replay reads the same age.
2. **F2.** The bank moved a purchase of 100.00 from Pa to Pb, then Pa2 replaces Pa, and one update has 30.00 under Pa and under Pa2. Expected 130.00; version 2 gave 160.00, main 130.00. `account_of` followed the newest link, which had moved to the other account. Now the journal says which account the feed belongs to.
3. **F3, not built.** A replaced feed withdraws a purchase that a removed connection also reported. See `rejected/f3/`. Decided on 2026-12-24: not built.

Follow-ups, no wrong total: `lose_feed` restores the digits only from the batch that set this one identifier; a correction can use a list that changed since it was read.

## Version 4, 2026-12-24: what the model settled, to be built on #412's merged code

The draft does not hold these points yet, except the three tests named at the end. They are fitted to #412's final code (`Silent`, `History`), not to the older copy in the draft.

1. Replay: #412's closed set, unchanged. A correction of feed F from A to B replays the accounts that share an identifier of one connection with the set, starting with {A, B}.
2. The word of an identifier (the wording of 2026-12-24, one definition with #412, NOT frozen until the runs on GitHub are read): a report is its identifier's word when the account of its feed holds the transaction. Two feeds of that account reported it: the report stays while the account still names one of them. Every other report is treated like a report of a feed that fell silent, also while its feed is still named. A correction reads the journal the same way:
   - A report that ended and was not the word went along only if the word of a feed that could speak left the same transaction earlier in that sync. Otherwise it is the bank's own withdrawal, unless the same identifier still has a live report.
   - A report of a connection removed before is never the bank's own word: it went along.
   - A statement said again sees only the links made before it was first said.
   Cases, by hand: 100.00 in one account, moved to the card, the card's identifier replaced, moved on, changed to 9.00: right 9.00, 109.00 without this point. A purchase that travels on to a third account, then its old feed corrected: right 100.00, 0.00 without it. Both are in `histories/short.txt`.
3. Refusal: a correction or an answer never puts two identifiers of one connection into one account when accounts ever named both at the same time. #412 refuses only when neither was replaced. Case: two purchases of 100.00 in two accounts, one identifier replaced, then joined: 100.00 for 200.00.
   - Stored: nothing new. The journal gives the accounts' identifiers after every batch; `Placements` collects the pairs while it reads them.
   - Cost: when a bank lists the old and the new identifier of ONE account together, the owner cannot join them. The account then counts twice at worst, never too little.
4. The bank's list is read when an update names an unknown account and when it withdraws something. "Read" means one complete `/accounts/get` in the sync whose storing transaction commits.
5. An account stops naming an identifier that a list read this way lacks. An identifier that returns goes to the account that named it last, and takes its purchases along.

Known limits, each too high or accepted, none newly too low:
- A purchase cancelled after its bank was removed stays counted: no message says so.
- After two wrong answers in a row: 9.00 for 109.00. Three corrections repair it.
- A removed bank's purchase, reported again under an identifier that is replaced, then withdrawn under the replaced one: 100.00 for 0.00. Played on the engine: the same on main and on #412, so no regression (`histories/part7_main.txt`, "replaced feed 1").
- Two equal purchases paired crosswise, both withdrawn by the bank through two connections that live at once: 100.00 for 0.00. Bagang keeps one live connection per bank, so it needs a bank without an institution identifier. When the first connection was removed before and never withdrew its purchase, 100.00 is right (`histories/short.txt`, S5).

Checked in the model only, against totals counted from the bank's messages: pending purchases, replaced identifiers, identifiers sent again, two copies in one update, refunds, a changed date. "Clean in the model" is the strongest wording until the engine has run parts 4 to 8. 216 of the enumerated histories cannot be played on the engine; the text says so. OPEN: 5 steps with replaced identifiers, and #375's own set at 5 steps.

Tests in the draft, `src/storage/sync/tests/rule.rs`, written, not compiled: `a_purchase_moved_to_a_card_changes_once_after_the_cards_feed_was_replaced`, `two_accounts_ever_listed_side_by_side_are_not_joined_after_one_was_replaced` (also after a restart), `a_purchase_survives_a_feed_that_goes_and_comes_back_around_a_wrong_answer` (0.00 for 100.00 without point 5). Each must be seen red without its point.
