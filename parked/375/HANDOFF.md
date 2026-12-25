# Ticket #375, parked on 2026-12-25

**State:** by decision of 2026-12-25, #375 (with #311), #432, #436 and #401 are built after the first real bank is connected. What exists is a model, fixed histories, texts and a Rust draft that was never compiled. There is no feature branch and no pull request. Amounts are cents in files, dollars in text.

Until then: one bank only, and it is not removed and connected again. Purchases of an account with a new identifier stay out of the total, and `bagang sync-status --owner` counts them as refused.

Words: a **feed** is (connection, Plaid account identifier). **Replaced** means that a live connection gives an account a new identifier. **main** is the engine today, **#412** is the correction command (ticket #329), **too low** means that a total misses a real purchase.

## 1. Where things are

Paths are relative to this folder.

| What | Where |
|---|---|
| Design, then order of work, then expectations, then possible cuts | `design375.md`, `phase2.md`, `expect375.md`, `cuts375.md` |
| Drafts for the pull request | `texts/pull-request.md`, `texts/records.md` (ADR sentences), `texts/tests.md`; `texts/quotes.py <commit>` checks every quoted old sentence |
| Draft of a ticket that is NOT filed | `texts/ticket-notice.md`; compare with #401 first |
| Fixed histories with exact totals | `histories/` (`part1` to `part16`, `short`, `judge`) |
| Rust draft, NOT compiled | `draft-on-0a57384.patch`, on commit `0a57384` of the branch of #412; new files `src/storage/sync/rule.rs` and `placements.rs` |
| Taken over from #412 | `from-412/` (section 5) |
| Model (Python) | branch `parked/375-model`: `model/` (engine, two checkers, sets), `model375/` (model of the question rule); `scripts-after-d010f06.patch` adds the helper scripts and the newest `model375/world.py` |
| How main's and #412's engine were built to play histories | `trial329.yml` |
| Designs that were tried and dropped | section 2, points 8 and 9, and `rejected/` |
| #432 | `432/README.md` stands alone |

## 2. The rule: decided, but NOT frozen

The question rule is a decision of 2026-12-23 and stays closed. The rest is decided too, but it was to be frozen only after the long runs of the final text, and those were cancelled: treat the text as decided and unmeasured.

1. **Which account.** Same last digits and exactly one old account without a feed: continue it. No such old account: a new one, counted at once. Anything else: one question, and that bank pauses until the answer. Names and Plaid identifiers decide nothing. Reason: ask only when the engine cannot know.
2. **An identifier that comes back** goes on in the account that holds its purchases, without a question; placed elsewhere, it takes its purchases along as a correction does. Reason: without that the model gave wrong totals even when every feed was where it belongs.
3. **One row never stands for two accounts ever listed at the same time** by one connection. Such an answer or correction is refused. Reason: a total too low. Price: a bank that lists the old and the new identifier of one account together counts it twice; the refusal text must say so.
4. **Whose word counts.** A report is its identifier's word when the account of its feed holds the transaction. Tie (two feeds in that account): the report stays if the account still names one of them. Every other report is treated like that of a silent feed. The tie stays: 531 totals too low without it.
5. **Withdrawn once.** In one update an identifier is withdrawn once: under the feed whose account held the transaction, else under a feed an account still names. Used when a correction is replayed. 33 rows too low without it.
6. **A correction is refused when an identifier in its set was replaced twice or more, or came back.** One condition, plain words, changes nothing. About 6,000 rows too low without the two refusals (3 and 6).
7. **In #436, before #375:** a withdrawal is a live feed's word only when that feed's account holds the transaction (23 rows too low without it); and a withdrawal under a replaced identifier, in the update that replaces it, ends only its own report (6.00 shown for 0.00 without it).
8. **Dropped: `moment` and `dumb`** (2026-12-25; both are switches of the model and are named in `model/engine.py`). Neither ever prevented a total too low; `moment` made 33 rows too high. Condition: both off on new seeds with 0 newly too low, else the piece comes back. NOT MEASURED.
9. **Not built: the matching condition ("form 2").** ADR-0006 decision 14 stays word for word. Reason: it makes a really removed purchase count for ever when the bank never says that it is gone (200.00, right 100.00).
10. **The account list is read** when an update names an unknown account, and also when it withdraws something.

## 3. What was seen, with run numbers

"Clean" means clean in the model or in played histories. Never call it proof.

- **Rule WITH `moment` and `dumb`, run 51669526697** (old text): a 7,042,734 histories, a2 4,310,500, b 11,543,104: 0 too low. c 10,069,183: 6 rows too low, main the same (families 1 and 2 below). c2 4,268,915: 1 too low, main the same (the equal purchase limit).
- **What each piece prevents: run 51674718153**, 23.2 million histories. The numbers in section 2 come from it, except the tie (local run, seed 41).
- **Older text, without "withdrawn once": run 51646392271**, every history of depth 5 and 29.4 million random ones: 0 too low. Its job `old` was red from a crash of the checker, repaired since.
- **Final text, small:** the permanent set of 7,678 histories: 0 too low, all 28 pinned differences met, planted twelfth fault found.
- **Real engine, main and #412, 0 different from the model:** 4,833 histories with 202,528 totals (51708753796, 51715616381); 18 hand-written with 140 totals; the healing of the limits, 19 histories (51717207457); today's #432 totals (51716383393, first job).
- **Red with a planted fault:** `f-keep`, `f-twice`, no tie (18.00 becomes 9.00, `part11`), the withdrawal rule of #436 (600 for 0). A pin or a named kind never hides them.
- **An independent check of the draft** found no total below the bank in the draft.

## 4. NOT MEASURED

All cancelled on 2026-12-25 before they printed a result. Their logs hold only the start of the job. Seeds 10011 to 10094 can be used again.

- **`d`** (any number of replacements, corrections) and **`faults`** (one planted fault for each kept piece and each refusal): run 51712091179.
- **Sets a, a2, b, c, c2, `fixed`, `j432`** with `moment` and `dumb` off: run 51717344917 and the later jobs of 51712091179.
- **Rule 3 of #432 against the real main** (newly too low, newly too high) and **the second judge**, which counts real purchases (`judge2`, `judge2b`, `judge2part`): run 51716383393.
- **At least 25 million histories** on the final text; the deep runs of the question rule (`model375/`, small runs only); its refusal 6 and "withdrawn once" are not in `model375/` yet.
- **Any Rust of #375.** The draft was never compiled, no test was run red.
- The first checker is **blind** for #432: it accepts 5.00 where 10.00 is right. "0 too low" of a set never covers that shape.
- Found late and not decided: (a) under the new rule 9.00 can stay in an account after a cancel (`part15`, history U1, too high, only with #375); (b) a repeated report that only went along leaves no journal trace, so a later replay can say the old amount again (100.00 for 9.00, too high); (c) `base` is too high in more fixed histories than main (187 against 27), not looked into.

## 5. From #412: `from-412/`

`README.md` names 24 tests and what the short reader does with each. Three patches, `patch -p1` in this order on commit `1a2a92c`: `tests-replaced-feeds`, `tests-random-replaced-feeds`, `long-reader`. Checked on 2026-12-25: all apply, and `sync.rs`, `sync/correct.rs`, `journal.rs` then equal those of commit `a06e5bf`. The patch is an older text with environment switches: take them out; leave out the dropped piece `moment` (switch `LATE`); its "withdrawn once" looks only at whether an account still names the feed, rule 5 asks first whose account held the transaction. Not checked: that the tests pass afterwards. Checked against #412 at `1fe0183`; its head on 2026-12-25 is `5bad84f`. `tests/model.rs` and `tests/trace.rs` are gone there.

## 6. Open question to the owner, and the named limits

**The question (no answer recorded; #375 does not merge before the yes):** may this stand as a known limit? It can happen today when a bank is removed and connected again; #375 adds a new identifier on a live connection.

> After a bank is removed and connected again, a new purchase with the same amount and date as an old one is taken for the old one until the bank sends the old one too. If the bank cancels the new one before that, the old one is missing as well. If the bank never sends it, only a file import brings it back.

| Old `p` 100.00, new `q` 100.00 (seen on the real engine) | Right | Shown |
|---|---|---|
| Bank connected again, `q` sent, `p` not yet | 200.00 | 100.00 |
| Then the bank sends `p` | 200.00 | 200.00 |
| Or first: the bank cancels `q`, `p` still not sent | 100.00 | 0.00 |
| Then the bank sends `p`, or a file with `p` is imported | 100.00 | 100.00 |
| A file with `p` AND `q` was imported, then `q` is cancelled | 100.00 | 200.00 until the import is excluded |

**Other named limits**, all to stand in the pull request; examples in `texts/pull-request.md`, `histories/part14.txt`, `part15.txt`:
- Two purchases that once shared one stored transaction: 5.00 for 10.00, main the same, only with a replaced identifier that came back. Heals when the bank sends both. Part of the owner's question.
- A purchase that moves to another account and back, across a replacement, can stay in the account it came from; in family 1 one purchase counts twice.
- Wrong answer, then the purchase moves: 100.00 for 200.00, repaired by `correct`, main the same.
- Accepted differences from main: one identifier kept both names (210.00, main 110.00, `part16` H2); main 0.00, new 100.00, right 0.00 after a move and a replacement; two accounts with the same digits listed together, 200.00 against 100.00: tell the owner before the first bank with this rule.

## 7. Next steps, in this order

1. Check that #412 is on main, and what changed since `1fe0183`; run `texts/quotes.py` with the new head. Read #375, ADR-0006 and ADR-0013 again: a record wins over this file.
2. Get the owner's answer to the question in section 6. Decide whether `texts/ticket-notice.md` adds anything to #401.
3. #436 first, its own small pull request, test first. #432 is its own pull request.
4. Measure: the workflow `sets.yml` runs only on the branch name `throwaway/375-model`: push `parked/375-model` under that name with `.github/workflows/sets.yml` touched (it starts a, a2, b, c, c2, fixed, `j432`). For `d`, `faults`, `judge2`, `judge2b`, `judge2part` add the names to its matrix. About 100 minutes a job, six at a time. Read each `VERDICT`; for any row below, look whether main is the same. The `main` column there already has the #436 repair; the real main is the option `x-along`, or the column `main` of `rules.py` and `judge2.py`.
5. One row too low because `moment` or `dumb` is off: that piece comes back. Else the text is frozen; then 25 million on new seeds; then remove the marks **[model running]** in `texts/`.
6. Rust from `draft-on-0a57384.patch` on a fresh `feat` branch from main, tests first (`texts/tests.md`, the race tests in `phase2.md`). The reader of the replay comes from `from-412/` (rules 4 and 5). Still missing in the draft: rules 2, 3, 5, 6 and 10 of section 2; an account that the list no longer names lets its feed go (`place_unknown`); after a correction, ending the pending purchases of replaced identifiers (`end_pending(connection, 0)`). `texts/` and `phase2.md` name the places. Load `rust-standards` and `money-correctness`.
7. Write down each changed expectation with old value, new value and ADR reason before committing it. Then CI, `/keel:review`, merge; #375 and #311 close with it.
8. After the merge delete `parked/375`, `parked/375-model` and the trial branches of #329 that only this ticket needs. The workflow `heal.yml` needs files of run 51715616381 that expire about 2026-12-28; `trial329.yml` shows how to build them again.

Two of the 22 quoted sentences in `texts/records.md` changed in #412 after they were checked (at `5bad84f`): the build order in ADR-0013 and one sentence in the product requirements. Write those two anew. In `records.md`, "docs375.py" marks a sentence that the draft patch already contains.
