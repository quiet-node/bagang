# What #412 leaves to #375

Made on commit 1a2a92c (branch trial/329-tests), 2026-12-24. Apply in this order, each with `patch -p1` on that commit's tree:

1. `tests-replaced-feeds.patch`: 24 fixed tests that need a replaced identifier on a live connection. Expected totals are unchanged.
2. `tests-random-replaced-feeds.patch`: the statements Replace, Return, Continue, Repair and WithdrawOld of the two random correction tests.
3. `long-reader.patch`: the pieces of the reader that no reachable history needs. It brings the measured long form of a06e5bf, with its environment switches: take those out.

Checked: all three apply, and `sync.rs`, `sync/correct.rs` and `journal.rs` are then byte for byte those of a06e5bf. Not checked: that the tests pass there after the change of the fixtures.

## The 24 tests, and what the short reader does with each

- `a_feed_that_a_repair_replaced_can_become_a_new_account_which_is_closed`: counts [(false, Some(1), Some("account-checking-2")), (true, Some(2), Some("account-card")), (false, Some(1), Some("account-checking-1"))], right [(false, Some(1), Some("account-checking-2")), (true, Some(2), Some("account-card")), (true, None, None)]
- `a_feed_that_a_repair_replaced_moves_its_purchases_and_moves_back`: stops at a step (called `Result::unwrap()` on an `Err` value: AccountReportedAlready)
- `a_purchase_moved_there_and_back_under_a_new_name_counts_once_after_a_correction`: counts [10000, 0, 10000], right [0, 0, 10000]
- `a_purchase_sent_again_as_pending_leaves_the_replaced_accounts_one_once_corrected`: counts [0, 0], right [0, 10000]
- `a_purchase_withdrawn_after_two_repairs_does_not_come_back`: stops at a step (called `Result::unwrap()` on an `Err` value: AccountReportedAlready)
- `a_purchase_withdrawn_under_all_its_names_stays_withdrawn_after_a_correction_there_and_back`: stops at a step (called `Result::unwrap()` on an `Err` value: AccountReportedAlready)
- `a_purchase_withdrawn_under_both_its_names_does_not_come_back_when_either_feed_moves`: stops at a step (called `Result::unwrap()` on an `Err` value: AccountReportedAlready)
- `a_purchase_withdrawn_under_its_later_name_first_stays_withdrawn_when_that_name_comes_and_goes`: counts 600, right 0
- `a_purchase_withdrawn_under_its_new_name_only_counts_again_for_the_replaced_feed_alone`: counts [0, 0, 0], right [0, 0, 10000]
- `a_purchase_withdrawn_under_two_names_of_replaced_feeds_stays_withdrawn_after_a_correction`: counts [0, 0, 10000], right [0, 0, 0]
- `a_purchase_withdrawn_under_two_replaced_accounts_at_once_stays_withdrawn`: stops at a step (called `Result::unwrap()` on an `Err` value: AccountReportedAlready)
- `a_repaired_account_answered_as_new_joins_the_one_whose_identifier_it_replaced`: stops at a step (assertion failed: ids(&setup.row(bank, NEW_FEED).choices).contains(&setup.account))
- `a_replaced_account_of_a_connection_that_is_still_there_keeps_its_purchase_after_a_correction`: stops at a step (called `Result::unwrap()` on an `Err` value: AccountReportedAlready)
- `a_replaced_account_put_with_one_the_bank_listed_beside_it_counts_equal_purchases_once`: stops at a step (called `Result::unwrap()` on an `Err` value: AccountReportedAlready)
- `a_replaced_feed_is_listed_as_ended_and_can_join_an_account_the_bank_still_reports`: stops at a step (assertion failed: replaced.ended)
- `a_replaced_feed_stays_where_the_owner_put_it_when_a_newer_feed_takes_its_purchase`: stops at a step (called `Result::unwrap()` on an `Err` value: AccountReportedAlready)
- `a_report_withdrawn_after_it_ended_with_another_does_not_come_back_when_either_feed_moves`: stops at a step (called `Result::unwrap()` on an `Err` value: AccountReportedAlready)
- `a_statement_of_one_of_two_accounts_listed_side_by_side_leaves_the_other_ones_purchase`: stops at a step (called `Result::unwrap()` on an `Err` value: AccountReportedAlready)
- `a_withdrawal_that_came_after_a_repair_ends_only_the_replaced_feeds_report_on_the_way_back`: stops at a step (called `Result::unwrap()` on an `Err` value: AccountReportedAlready)
- `a_withdrawn_report_of_a_replaced_feed_does_not_come_back_when_either_feed_moves`: stops at a step (called `Result::unwrap()` on an `Err` value: AccountReportedAlready)
- `an_account_back_at_its_first_feed_counts_every_purchase_that_feed_reports`: counts 11000, right 21000
- `an_account_that_was_replaced_came_back_and_was_replaced_again_speaks_for_itself_in_between`: stops at a step (called `Result::unwrap()` on an `Err` value: AccountReportedAlready)
- `an_answer_that_moves_no_purchase_is_kept_for_a_replaced_feed`: stops at a step (called `Result::unwrap()` on an `Err` value: AccountReportedAlready)
- `an_answer_that_moves_no_purchase_is_kept_for_a_replaced_feed_and_an_account_that_is_reported`: stops at a step (called `Result::unwrap()` on an `Err` value: AccountReportedAlready)

## Totals that need a replaced identifier on a live connection

On main or on the short reader: 210/110, 200/100, 0/100, 60/66 and 5.00 for 0, the one-correction history, part10.txt, part3 # 77 (last totals 100 0 0 and 100 0 100), part3 # 60 and # 66 (expected lines become 0). The histories are in `../histories`.
