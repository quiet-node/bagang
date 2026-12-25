# Order of the Rust work, once #412 is on main

Written on 2026-12-24. `v2` and `mine` mean older copies of the draft; `draft-on-0a57384.patch` replaces both, so points 1 and 2 are done up to `0a57384`.

1. Diff merged #412 against `4397d1c` and take the changes. Known: `Journal::withdraw` has the parameter `by_live_feed`, `apply` runs the removals twice, `Step.left` holds the entry (all three are in `v2/src` already, by reading the uncommitted diff). New in #412 and not in `v2`: `storage/owner_undo.rs`, `storage/scaling_tests.rs` (its `Changes` literal needs `accounts: None`), and four tests in `sync/tests/correct.rs`.
2. Reconcile `History::close`: `v2` compares feeds by `by_age`, #412 by their place. Keep `by_age`, and keep its rule that an ended report follows a newer one only when that one ended before it.
3. Branch `feat/375-...` from origin/main. Fit the draft onto it.
4. Prove red first:
   - `a_connect_places_its_accounts_by_what_holds_when_it_is_stored` (`storage/sign_in/tests.rs`);
   - `a_connect_stored_after_a_correction_goes_on_in_the_account_that_holds_the_purchases` (`storage/sync/tests/rule.rs`);
   - against the version 2 code (`mine` plus the old `account_of`, `earlier_name`): `a_feed_the_bank_goes_back_to_changes_and_withdraws_what_the_feed_between_sent` (22_000 for 12_000, 13_000 for 3_000), `a_correction_there_and_back_keeps_what_the_feed_the_bank_went_back_to_said_last`, `a_bank_that_goes_back_and_forth_between_two_feeds_changes_the_purchase_each_time`, `a_replaced_feed_belongs_to_its_account_also_after_its_newest_purchase_moved_away` (16_000 for 13_000).
5. Compare the real red list with `expect375.md`, and give the ADR reason for every changed expectation before it is committed.
6. F3 (`rejected/f3/`) is not built (decision of 2026-12-24).
7. Green, push, CI, `/keel:review`, merge, clean up.
