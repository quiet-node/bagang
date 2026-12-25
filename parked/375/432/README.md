# Notes for ticket #432

Written 2026-12-25 together with the work on #375. Line numbers are those of `main` at `9b6b4f2`. Read the ticket first, then this file; nothing else is needed. All amounts are cents in the files and dollars in the text.

## State

- Rule 3 (below) is chosen under two conditions: no total newly too low against the real `main` in the long counts, and the six variants right on the real engine.
- **PARKED on 2026-12-25 by decision: this ticket is built after the first real bank.** **Neither condition is met. The counts are NOT MEASURED:** GitHub runs 51712091179 (job `j432`) and 51716383393 (`judge2part`, `judge2`, `judge2b`) were cancelled before they printed a result. To measure: `../HANDOFF.md`, section 7, step 4. No Rust of rule 3 exists, so the variants are right in the model only.
- Today's wrong totals are seen on the real engine of `main` (31d82be, run 51716383393, first job): `model/i432_today.txt`, `v432_today.txt`, `v432_today2.txt`, 126 totals, 0 different from the model. C1 to C3 were not played there: `main` has no correction.
- The limit in `model/limits.txt` that shows 5.00 for 10.00 (two purchases that once shared one stored transaction) heals when the bank sends both purchases, or by a file import: played on the real engine, run 51717207457; histories in `../histories/part15.txt`. It needs the replaced identifiers of #375.
- Order: after #412 is merged. Its own branch and its own pull request. Money is test first.

## The fault

Connection 1 reports `p`, 5.00, in account 1 and `q`, 5.00, in account 2, and is removed. Connection 2 of the same bank reports `r`, 5.00, in account 1: it is taken for `p`, which is right. Then `r` moves to account 2. The report of `p` goes along, and lands on the stored purchase of `q`. Two purchases have become one: 5.00 for 10.00, and it stays.

## Rule 3

> Two identifiers of one removed connection are one purchase only when one stored transaction once had a link of each of them. Otherwise they are two purchases.

No new storage: a row of `transaction_links` is never deleted, and its transaction, source and identifier never change (triggers, checked on the real schema). Only `removed_at` changes. So the evidence cannot get lost. It can be added: `settle_copies` ends a link and makes a new one on another transaction.

## Two places compare feeds and need the rule

1. `src/storage/sync.rs:1246` `matching`; the filter is line 1261.
2. `src/storage/sync.rs:1435` `settle_copies`; the comparisons are lines 1459 and 1476, and the count is `COUNTED_BEYOND_REPORTED`, `src/storage/owner_undo.rs:46`.

Shown in the model by leaving one out: with matching repaired and the count left as it is, both cases of the ticket still give 0.00 and 5.00, because the settling joins the two again.

## What changes in the four places the query feeds

Today the query takes, per feed, how many stored purchases that feed reports, and the largest of these numbers is how many may count. A removed connection must instead count its separate purchases (rule 3) over all its feeds.

| Place | Today, once `p` and `q` stand apart in account 2 | With the rule in the query |
|---|---|---|
| `sync.rs:1448` `settle_copies` | joins them: 5.00 for 10.00 | leaves them |
| `imports.rs:166` `exclude_import` | a file lists both; excluding it is refused with `ExclusionWouldCountTwice` | the exclusion goes through, 10.00 stays |
| `owner_undo.rs:226`, `:300`, `:336` | undoing the owner's duplicate mark, or an exclusion, is refused with `UndoWouldCountTwice` | the undo goes through |
| `journal.rs:305` `assert_counted_once` (test builds only) | would panic on the right totals | passes |

So repairing only `matching` would also make two owner commands refuse something that is right.

`sql/` holds a sketch of the changed query and plays it on the real schema: `python3 sql/t.py` (`REPO` and `REF` choose the repository and the commit). **It is a sketch.** It was tried on these few rows only. "Once on one transaction" is not transitive (p with q, q with s), and the sketch does not treat that case with care: decide it and test it. Its speed was not measured.

## Rules that were tried

| Rule | Verdict | Why |
|---|---|---|
| 1: always two purchases | out | after a correction it counts one purchase twice (C3: 10.00 for 5.00), also in five lines of the older histories |
| 2: one when one account identifier is older than the other | out | a guess from age; too low on P2 (5.00 for 10.00) |
| 3: one only when the stored links say so | chosen | see the price below |
| 4: both links live at the same time | out | does not repair X2 |
| 5: both on one transaction when the connection was removed | out | repairs X1 and X2, but too high in five lines after a correction (600.00 for 300.00), worse than `main` |

## History files

`bash run.sh` plays them all; `bash run.sh all` prints every total. A line `= a b` is the right total, by hand, never from the engine.

- `fixed.txt`, rule 3 gives every total:
  - the two cases and the three controls of the ticket;
  - V1 to V5, V9, V10: the variants. Today they give 5.00 for 10.00 at some step. The six that need no new account identifier on a live connection, so they can happen today, are V1, V2, V3, V4, V9 and V10. `model/v432_today.txt` holds today's totals for them;
  - C1, C2, C3: a correction by the owner. Rule 3 is right in all three; rule 1 fails C3;
  - W1 to W3: `p` cancelled, an equal `q` takes its stored purchase and moves, `p` comes back. Right today and under rule 3.
- `pair.txt`, P1 and P2: **the same messages from the first to the last, and different right totals** (5.00 and 10.00). No rule can get both right. Rule 3 gives 10.00 to both. This pair is the reason in the ADR sentence: when nobody can know, the total is not too low.
- `limits.txt`, rule 3 does NOT give every total:
  - X1, X2: two purchases that once shared one stored transaction. 5.00 for 10.00, the same as today. Needs an account identifier that was replaced on a live connection and then came back, so only possible with #375;
  - V6: one purchase under two accounts listed side by side, never withdrawn. 10.00 for 5.00 already before the removal; today it heals later, under rule 3 it does not.

## The price, a named limit

A bank gives an account a new identifier, sends an old purchase again under a new identifier in ANOTHER account, and never withdraws the old one. That purchase counts twice, 10.00 for 5.00. `main` counts it twice too, until a later move joins the two; under rule 3 they stay two. Fixed histories: P1 and V6.

## Tests, red first

1. The two cases of the ticket (L4 and L5 in the notes of #412). #412 brings them as `two_purchases_of_a_removed_connection_stay_two_when_a_new_connection_moves_one` in `src/storage/sync/tests/reachable.rs`, together with the two controls at 6.00 (seen on `origin/trial/329-real-tree` at 26b4c3b; look again after the merge). `exempt_until_fixed(432, ...)` lets today's totals pass there: take the exemption away first and see both cases red.
2. The third control, `q` first in `A` (green before and after).
3. V1 to V5, V9, V10, C1 to C3, W1 to W3, P2.
4. P1, V6, X1, X2 as tests that pin the limits with their totals.
5. Exclusion of a file: play case 1, import a file that lists both purchases in account 2, exclude it, undo the exclusion. 10.00 at every step, nothing refused. Write it so that it fails with only `matching` repaired.
6. Owner's duplicate mark: case 1, mark `r` a duplicate of `q` (5.00), undo it (10.00).
7. The random tests of syncs, removals, corrections and imports; and one planted fault (rule in `matching` only) that they must find.

Tests 5 and 6 were NOT played as histories: the model has no exclusion and no duplicate mark. Only the query was tried, on rows made by hand (`sql/t.py`). Undoing a correction does not exist: #412 refuses it, so there is nothing to test there.

## Records

- ADR-0006, one sentence, for example: "A report of a removed connection that goes along with a moved purchase never joins another purchase that connection reported, unless one stored transaction once carried both identifiers; when the messages cannot tell one purchase from two, two are counted."
- ADR-0023 decision 5 says "the arriving feed" for a match; it must agree with that sentence.

## Traps

- The yardstick "totals from the messages" of the older sets is blind to this fault: it accepts 5.00 where 10.00 is right. Use `model/judge2.py`, which counts the real purchases.
- The random generator makes the shape only with `PART=1`.
- In a history file, `new 1 An` always makes a NEW account. To give an account a new identifier write only `open 0 1 An`.
- An identifier both sent and withdrawn in one `sync` counts as withdrawn (ADR-0006 decision 6). A move is only the new line.
- `playfile.py` cannot play `pair.txt`: its second checker does not know an account that is listed later. `rules.py` plays it.
