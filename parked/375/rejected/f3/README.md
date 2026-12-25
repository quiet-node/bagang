# F3: when a replaced feed withdraws a purchase that a removed connection reported too

Decided on 2026-12-24: not built. The case is a known limit, written in `texts/records.md`, ADR-0013 change 13. Nothing of it is in the draft. The tests were not compiled.

**The rule proposed:** when the bank withdraws a purchase, every older report of the same purchase ends with it, unless a newer feed still reports that purchase.

| Case | What the bank does | True total | Today (the draft) | With the rule |
|---|---|---|---|---|
| The purchase was cancelled | withdraws its only report | 0.00 | 100.00, wrong | 0.00 |
| The purchase happened | withdraws the report under the old identifier, and sends none under the new one | 100.00 | 100.00 | 0.00, wrong until the bank sends it |

The first withdrawal is the same message from the bank in both cases, so the engine cannot tell them apart. Main gives 0.00 in both while no one signs in again, and 100.00 in both after a repair sign-in. The rule trusts the bank's last word, as the owner settled on 2026-12-23: the bank is the one source of truth.

**If approved:** in `Journal::withdraw`, `decided` is the transaction unless a live link of the same connection on it stands under a strictly newer name (`earlier_name`). `say_again` uses the same answer. One existing test changes: `a_withdrawal_that_came_after_a_repair_ends_only_the_replaced_feeds_report_on_the_way_back` (`sync/tests/correct.rs`): 5.00 to 0.00 after the withdrawal and after the correction there and back; (5.00, 0.00) in between stays. ADR-0006 decision 11 loses "a later withdrawal by the replaced feed ends its own link".
