# F3: what each version counts, in dollars

Written 2026-12-24. Nothing here is decided or built. This file corrects one sentence of `README.md` (see "Check of the earlier table").

**The rule (F3):** when the bank withdraws a purchase, every older report of the same purchase ends with it, unless a newer feed still reports that purchase.

## Words

- **Feed:** one connection plus the bank's identifier for one account. A1 and A2 are the old and the new identifier of the same account on connection C1.
- **C0:** an earlier connection to the same bank that reported the same purchases and was then removed. Its reports stay live in the store: removing a connection ends only its reports of pending purchases (`remove_connection`). The new connection C1 continues the same account.
- **Withdraw:** the bank sends the identifier of a purchase in its `removed` list.
- **Took A2:** the stored account now names A2, so A1 is a replaced feed.

**A repair sign-in does not do that today.** In main and in #412 a repair stores only its time, clears the error and makes the next sync due (`finish_repair`, the same text in both). No product code of main gives an account of a live connection another identifier; only a new connection does (`reopen_account`). In #412 a correction moves a feed to another account, but the feed keeps its identifier. "Took A2" therefore happens only in tests, and in the planned #375, where a sync places the new identifier from the bank's list. Situations 2 and 4 are given both ways.

## The table

Start of every row: the account holds two old purchases, p1 of 100.00 and p2 of 40.00, and a recent one, p3 of 10.00. Total 150.00. With C0: C0 reported all three, was removed, then C1 reported all three under A1. Without C0: only C1 did. All reports are live when the steps begin.

**Danger (b):** the bank withdraws p1, p2 and p3 under A1 and sends again only the recent 10.00, with a new purchase identifier n3. All three purchases happened, so the true total is 150.00.

**Single cancellation:** the bank withdraws p1 because the 100.00 was cancelled. The true total is 50.00.

| Situation | Steps | C0 | True | main | #412 | #412 + F3 | Reason |
|---|---|---|---|---|---|---|---|
| 1. (b), no repair | withdraw p1, p2, p3 (A1); n3 sent under A1 | without | 150.00 | **10.00** | **10.00** | **10.00** | C1's reports were the only ones, and the bank ended them. |
| | same | with | 150.00 | **10.00** | **10.00** | **10.00** | The account still names A1, so A1 decides, and C0's reports end with its own. |
| 2. (b), after a repair as built today | repair; then as 1 | without | 150.00 | **10.00** | **10.00** | **10.00** | The repair changes no identifier, so this is situation 1. |
| | same | with | 150.00 | **10.00** | **10.00** | **10.00** | Same as situation 1. |
| 2. (b), after the account took A2 (#375) | account takes A2; withdraw p1, p2, p3 (A1); n3 sent under A2 | without | 150.00 | **10.00** | **10.00** | **10.00** | No other report of p1 and p2 exists that could keep them. |
| | same | with | 150.00 | 150.00 | 150.00 | **10.00** | Today a replaced feed ends only its own report, so C0's keep p1 and p2; with F3 C0's reports end too. |
| 3. p1 cancelled, no repair | withdraw p1 (A1) | without | 50.00 | 50.00 | 50.00 | 50.00 | The only report of p1 ends. |
| | same | with | 50.00 | 50.00 | 50.00 | 50.00 | A1 decides, and C0's report of p1 ends with it. |
| 4. p1 cancelled, after a repair as built today | repair; withdraw p1 (A1) | without | 50.00 | 50.00 | 50.00 | 50.00 | The repair changes no identifier, so this is situation 3. |
| | same | with | 50.00 | 50.00 | 50.00 | 50.00 | Same as situation 3. |
| 4. p1 cancelled, after the account took A2 (#375) | account takes A2; A2 has not sent p1; withdraw p1 (A1) | without | 50.00 | 50.00 | 50.00 | 50.00 | The only report of p1 ends. |
| | same | with | 50.00 | **150.00** | **150.00** | 50.00 | Today C0's report keeps the cancelled p1; with F3 it ends. |

Bold: wrong total.

Three variants of the steps:

- **Order.** The rows of danger (b) give the same final total when the withdrawal and n3 arrive in one sync, the withdrawal first, or n3 first.
- **The recent window arrives under an identifier that no account names.** In situations 1 and 2 as built today, n3 is then refused as an unknown account and shown, not stored. All three columns give 0.00 instead of 10.00, with and without C0.
- **A2 had already sent all three purchases again (n1, n2, n3) before p1 was cancelled.** The bank then withdraws n1, or p1 and n1 together: 50.00 in all three columns, with and without C0. If it withdraws only p1, the purchase still stands under A2: 150.00 in all three columns, which is right.

## Does main already lose the history in (b) when no repair was done?

**Yes.** Main falls from 150.00 to 10.00, with and without C0, and so does #412. F3 changes nothing there. No guard at run time refuses such an update (ADR-0006 decision 16). The rows and their categories stay stored, but the purchases are not counted until the bank or another source reports them again. A bank file that also reports a purchase keeps it counted in every column, because the bank's withdrawal never ends a file's report.

So F3 does not create the loss. It extends it to one more case: the account took A2, and an older report existed. In that case F3 is 140.00 lower than main, and main is right.

## Where the columns differ

Main and #412 agree in every cell. F3 differs from them only when all of these hold: the account took a new identifier, the withdrawal comes under a replaced one, no newer feed of the connection reports the purchase on the same stored transaction, and an older report of it is still live.

- **Cancelled purchase:** F3 is right (50.00), today is 100.00 too high.
- **Withdrawn history that did happen:** today is right (150.00), F3 is 140.00 too low, for good if the bank never sends it again. If the bank sends p1 again under A2 later, F3 shows 50.00 until then and 150.00 after.

When the withdrawal comes, the message for one purchase is the same in both cases, so no rule can tell them apart from that message alone.

**The older report does not need a removed connection.** An older feed of the same connection is enough: A1 reports all three, the account takes A2, A2 sends all three again as n1, n2, n3, then the account takes A3, and nothing is withdrawn under A1.

| Then the bank | True | main | #412 | #412 + F3 |
|---|---|---|---|---|
| cancels the 100.00: withdraws only n1 (A2) | 50.00 | **150.00** | **150.00** | 50.00 |
| danger (b): withdraws n1, n2, n3 (A2) and sends only the 10.00 under A3 | 150.00 | 150.00 | 150.00 | **10.00** |

## Danger (a): equal purchases

All amounts are 100.00, on the same day. Two real purchases.

1. C0 reports x and y, and is removed. C1 reports p and q under A1. The store holds two transactions: T1 with x and p, T2 with y and q. Total 200.00.
2. The account takes A2. A2 sends only q2, which is the same purchase as q. The engine cannot see that. Both transactions fit equally well, so it takes the older one: T1 has x, p, q2.
3. The bank cancels p: it withdraws p under A1. The true total is now 100.00.

| Column | Total after step 3 | Reason |
|---|---|---|
| main | **200.00** | Only p ends. T1 is kept by x and q2, T2 by y and q. |
| #412 | **200.00** | The same. |
| #412 + F3 | **200.00** | q2 stands on T1 under a newer name, so F3 takes it for a newer report of p, and only p ends. |

- Without C0 all three columns give 100.00: q2 alone keeps T1 and q alone keeps T2, so the engine joins them.
- With a repair as built today the account keeps A1, A1 decides, and x ends with p: 100.00 in all three columns.
- If the bank then also withdraws q under A1, F3 comes to the right 100.00, because y ends with q. Main and #412 stay at 200.00.

## Check of the earlier table

`README.md` looks at one purchase of 100.00 that C0 reported too, and says main gives 0.00 in both cases without another sign-in and 100.00 in both after a repair sign-in.

- **Without another sign-in: confirmed.** Main gives 0.00.
- **After a repair sign-in: refuted for the product code.** A repair changes no identifier, so main and #412 give 0.00. The 100.00 is right only once the account took another identifier. `danger_tests.rs` does that by writing the new identifier into the database itself (`continue_account`).
- Its two "Today" and "With the rule" columns hold for an account that took a new identifier: 100.00 and 0.00 in both cases.

## How this was checked

- **Code read:** main at `5595c98`, `src/storage/sync.rs` and `src/storage/sign_in.rs`. #412 as its work tree stood on 2026-12-24: commit `cc38b1c` plus uncommitted changes, `sync.rs` with SHA-256 starting `1eda435cd50e`. The totals were written down from the code first.
- **Model run:** the Python model of the rules, with F3 added as an option, gives the same total in every cell. No cell differed. The model was written from the same code, so it is a second look and not a proof.
- **Run it again (under a second):** the script `table.py` was not kept; the totals above are its output. It exits with an error if a total differs from the reading.
- **Not checked:** no Rust test was compiled or run. Whether Plaid or a bank ever does danger (b), and whether a repair ever changes its identifiers, was not looked up. File imports, pending purchases and corrections after these steps were not run.
