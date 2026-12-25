# Cuts for #375: 83 code lines can go, 475 to about 392. Plan of 120 to 200 is not reachable by cutting.
Read only. Nothing compiled, no test run. "Proven" = by reading code and tests. Line counts = code lines without comments and blanks, estimated by hand, plus or minus 5. Paths under the draft's folder.

## 1. Cuts
| # | file:line | what | saved | proof | certainty |
|---|---|---|---|---|---|
| A | storage/sync/rule.rs:290-317; sign_in.rs:735; ops/bank.rs:464, 558 | Drop `check_continued`. `finish_connect` takes the list and the answers, runs `questions` + `fit` inside its transaction, as `answer_accounts` does. | 23 (rule.rs 27; sign_in.rs +3, ops/bank.rs +1) | Criterion 3, 6. Today two paths decide: `fit` before the transaction, `check_continued` in it. Same state at read and write: `questions` gives the same result, same rows placed, same total. State changed: the new path refuses, nothing stored, sign-in stays answering. It also closes bug 1. "Named twice" stays in `fit`. | High for product: only caller is `ops::bank::finish`. Tests must change input: 3 files call `finish_connect` with `NewAccount` (sign_in, imports, restore tests). Cases at sign_in/tests.rs:440, 522, 588 continue a closed row with no feed; the rule never offers that row, so those fixtures need a feed (`add_dropped_account`). Keep every assertion. |
| B | rule.rs:133-138, 245-254 | One `questions`, not a free fn plus a wrapper. Body goes in `Reader::questions`; journal code calls `Reader { conn: self.tx }.questions(..)`. | 7 | No logic change. Same construction exists: storage/jobs.rs:227. Write `Vec<_>` at line 155, else rustfmt wraps it. | High |
| C | rule.rs:333-336, 356-377; sync.rs:769-770, 793-795, 887-889 | Drop `give_feed` and the `replaced` set. `end_pending(connection)` gets one predicate: connection removed, or no account row names the link's `provider_account`. Callers use `set_feed`. Call it at the end of `place_accounts`, at the end of `apply`, in `correct_account` straight after `to` gets the feed (correct.rs:490), and in `remove_connection`. | 29 (rule.rs 24, sync.rs 6, correct.rs +1) | Criterion 2; this is the wording of design375.md:27. Pendings are never in the total. `to`'s old feed is always (1) of a removed connection, whose pendings `remove_connection` already ended, or (2) an identifier of this connection that the list dropped, now unnamed. Sequence: p-1 of 10.00 under FIRST_FEED, card reissued, row takes NEW_FEED: FIRST_FEED unnamed, p-1 ends, total stays 20,000.00. Late pending p-9 under FIRST_FEED: ends at the end of `apply`. A category still carries: `replace_pending` also reads ended links. | High. WARNING: in `correct_account` call it only in the `named && !reported` branch. Called always, it breaks sync/tests/correct.rs:1450 (pending of a replaced feed must move). |
| D | sync.rs:783-788, 893-910; correct.rs:477 | Needs C. Fold `last_account_of` into `account_of` (`coalesce` of the row, else the newest link). | 18 | Decided fallback unchanged: same two lookups, same order. correct.rs:477 must become `left.names(feed)`: same transaction, `left` loaded before any change, and unique index `accounts_by_provider_account` (upgrade/4.sql:41) makes both tests equal. | High. WARNING: without the correct.rs:477 change, `named` turns true for a replaced feed, and a correction would close the wrong row. |
| E | rule.rs:325-329 | Drop the query for the batch actor. Pass `owners: bool`. | 4 | Criterion 7. `place_unknown` runs only from `apply`, whose batch is always `Actor::Engine` (sync.rs:249); connect and `ops::answer_accounts` are always `Actor::Owner`. Same entries written. | High |
| F | rule.rs:145-154 | `known`: compare `stored.feed` directly, no `Feed` built. | 2 | Same comparison. | High, cosmetic |

Looked at, NOT a cut:
- client.rs:780-795 (offers no account twice, about 17 lines): no criterion needs it, as the server refuses a double answer. But client/tests.rs:122 pins it. A test is not cut.
- storage/sync.rs:168-176, second query of `connections_to_poll`: could be one subquery, about 5 lines. Style only, not proven.
- `lose_feed` digits (correct.rs:538-555): needed. Without it a corrected account keeps 9999, and the next connect asks or continues wrongly.

## 2. Lines
| | now | after A to F |
|---|---|---|
| rule.rs | 335 | 271 |
| storage/sync.rs | +54 | +30 |
| whole draft, net | +475 | about +392 |

Moved, not new: 95 of the 335 lines of rule.rs stand word for word in base's sign_in.rs, bank.rs, correct.rs or sync.rs (script compare, lines over 5 characters; includes some common lines, so an upper bound for exact copies). Whole blocks moved: `Question`, `SignInAnswer`, `fit`: 64 lines, 32 word for word. Rest is new or rewritten.

## 3. What stays in rule.rs
- `Question`, `SignInAnswer` (15-36): moved. Criterion 2, 5: what is asked, what is answered.
- `Stored`, `Bank`, `same_bank`, `names`, `Bank::is` (38-88): criterion 1. Bank by connection, identifier or name: drop one and a reissued or renamed bank reads as new, 40,000.00 for 20,000.00. `used` keeps a row that a correction abandoned out of the choices.
- `stored_accounts` (90-124): criterion 1, 5. Who is still reported; an identifier the list dropped counts as not reported.
- `digits` (126-131): criterion 1. Empty digits match nothing.
- `questions` (133-194): criterion 1, the rule itself.
- `fit` (196-243): moved. Criterion 6, and "counted once": one old account taken twice would lose a feed.
- `place_unknown` (257-269): criterion 1, 4. Decides in the storing transaction, or refuses the whole update.
- `answer_accounts` (271-288): criterion 5, 6. Removed check: a poll can end the connection between list and write. Clearing `last_failed_at` lets the sync run at once.
- `place_accounts` (319-354): criterion 2, 7. New identifier and digits, `decided_by`.

## 4. Bugs met (from reading, not reproduced)
1. **Connect can store a decision that no longer holds.** `questions` and `fit` run before the transaction, and connect takes no `environment_turn`. Window is milliseconds. Totals go above the bank's, never below; `correct_account` repairs both.
   - (a) Old account X, 20,000.00, removed feed. Connect reads "continues X". The owner's `correct_account` moves X's feed to Y and commits. `check_continued` still takes X, because `|| one.account.closed` (rule.rs:310) lets an abandoned row pass. Next sync puts 20,000.00 in X, Y holds 20,000.00: total 40,000.00, bank says 20,000.00.
   - (b) X is reported by live connection L, stored without a bank identifier, so `refuse_held` does not see it. Connect reads "new". L is removed. `check_continued` skips new accounts, so nothing asks: 40,000.00 for 20,000.00. Breaks criterion 3. Cut A closes (a) and (b).
2. No other. Checked and fine: `replay` never brings back an ended pending (`say_again` repeats posted facts only); `end_pending` runs after `settle_copies`, not before as design375.md:27 says, with no effect on totals, as a pending is not counted.
