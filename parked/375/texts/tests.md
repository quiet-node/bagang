# Tests of #375

All amounts are invented. Nothing was compiled or run. **Red first** says what is expected on #412's branch, from reading: "yes" means the test fails there (that branch refuses a purchase of an unknown account and has no rule, pause or answer, so most new tests also do not compile there). "guard" means the behavior is expected to hold there already. Every red result has to be seen before the code changes. **[model running]** marks a test whose steps or totals depend on the working rule that is still being tried.

Decisions: "13/5" is ADR-0013 decision 5, "6/14" is ADR-0006 decision 14, "26/13" is ADR-0026 decision 13.

Files: R = `src/storage/sync/tests/rule.rs` (new), SI = `src/storage/sign_in/tests.rs`, SY = `src/sync/tests.rs`, OB = `src/ops/bank/tests.rs`, CL = `src/client/tests.rs`, LV = `src/sign_in/live/tests.rs`, IM = `src/storage/imports/tests.rs`.

## 1. Histories of replaced identifiers (all new, not yet written)

"X" and "Y" are the two real accounts of connection 1, listed at first as P1 (digits 1111) and P2 (digits 2222). "Replace P1 by P1n" means the bank's list names P1n in place of P1, with the same digits, so the engine continues the account. The second rule under each case is the first form of the change (v2/src), which each test must also fail against.

### 1.1 `a_correction_to_a_new_account_keeps_a_later_purchase_of_the_returned_identifier` (R, 13/5, 6/14) [model running]
Red first: yes.
1. Connect 1 listing P1. Buy p 100.00. Total 100.00.
2. Replace P1 by P1n. Total 100.00.
3. Correct P1 to a new account. Total 100.00.
4. Replace P1n by P1, answer that P1 continues the first account. Buy q 100.00. **Total 200.00** (first account 200.00, the corrected one 0.00). The faulty rule gives 100.00.

### 1.2 `a_returned_identifier_takes_along_what_a_correction_gave_the_other_account` (R, 13/5, 6/14) [model running]
Red first: yes.
1. Connect 1 listing P1 (X) and P2 (Y). Buy p 100.00 in X. Total 100.00.
2. Replace P1 by P1n. Correct P1 to Y. Total 100.00.
3. Replace P1n by P1. Buy q 100.00 in X. **Total 200.00** (X 200.00, Y 0.00). The faulty rule gives 100.00.

### 1.3 `a_correction_after_a_change_in_the_other_account_loses_neither_purchase` (R, 6/14) [model running]
Red first: yes.
1. Connect 1 listing P1 (X) and P2 (Y). Buy p 100.00 in X, q 100.00 in Y. Total 200.00.
2. Replace P1 by P1n. The bank changes q to 9.00. Total 109.00.
3. Correct P1 to Y. **Total 109.00** (Y 109.00, X 0.00). The faulty rule gives 9.00.

### 1.4 `a_bare_withdrawal_after_the_bank_went_back_reads_the_list_first` (R, 13/5, 6/11, 6/14) [model running]
Red first: yes.
1. Buy p 100.00 under P1. Total 100.00.
2. P2 replaces P1, continues the account, and sends the same purchase as p2. Total 100.00.
3. One update holds only the withdrawal of p2, and the bank's list names P1 again. **Total 100.00.** The faulty rule gives 0.00.

The fixture step "sends the same purchase as p2" is an assumption: without a report under P2 there is nothing to withdraw there. Check it against the model's history before writing.

### 1.5 `a_returned_identifier_answered_as_the_corrected_account_keeps_the_purchase_there` (R, 13/5, 6/14) [model running]
Red first: yes.
1. As 1.4, steps 1 and 2. Correct P2 to a new account. Total 100.00.
2. P1 returns, and it continues that new account (by the owner's answer when the digits leave a doubt). The same update withdraws p2. **Total 100.00: the new account 100.00, the first account 0.00.** The faulty rule gives the reverse.

Which digits make this a question rather than an automatic continuation must be fixed against the model's history before writing.

### 1.6 Known limit: `two_identifiers_of_one_account_listed_together_count_one_purchase_twice` (R, 13/5 "Accepted prices")
Red first: yes (that branch gives 100.00).
1. Connect 1 listing P1 (1111), with no purchase.
2. The list names P1 and P2, both 1111, and the bank sends the same 100.00 purchase under both. No account is unsupplied, so P2 is a new account without a question. **Total 200.00. Main counts 100.00.** This is worse than main and needs to be shown to the owner: the bank reports one account under two identifiers at once, the engine cannot tell this from two real cards with the same last digits, and it counts both until the bank stops sending the old one and the owner corrects the decision with `bagang bank accounts`.

### 1.7 Known limit: an equal purchase after a new identifier (R, ADR-0006 "A limit")

Pinned as it is today, named as a limit, not as a wanted total. The histories are in `histories/part12.txt`. The same limit when a bank is removed and connected again, which can happen before this change too, is in `histories/part13.txt` (19 totals): one test more, with the same rows.

| Test | Steps with the total after each | Right total |
|---|---|---|
| `a_new_purchase_is_taken_for_an_equal_old_one_until_the_bank_sends_the_old_one_too` | p 100.00 under P1: 100.00. P2 replaces P1: 100.00. P2 sends q 100.00, same date: **100.00**. P2 sends p: 200.00 | 200.00 from q on |
| the same test, both in one update | 100.00. 100.00. P2 sends q and p: 200.00 | 200.00 |
| the same test, repaired by the bank's file | 100.00. 100.00. **100.00**. File with two purchases of 100.00: 200.00. P2 sends p: 200.00. P2 withdraws q: 200.00. The import is excluded: 100.00 | 200.00, and 100.00 after q is withdrawn |
| the same test, the new purchase is cancelled first (`histories/part15.txt`, 1) | 100.00. 100.00. **100.00**. P2 withdraws q: **0.00**. P2 sends p: 100.00 | 200.00, then 100.00 |
| the same test, repaired by a file after the cancel (`part15.txt`, 4) | as above to **0.00**. File with p: 100.00. P2 sends p: 100.00 | 100.00 |
| the same test, an identifier that comes back | P2 replaces P1 before any purchase. p 100.00 under P2: 100.00. P1 comes back and sends q 100.00: **100.00**. P1 sends p: 200.00 | 200.00 from q on |

Red first: the pinned 100.00 is not red without the code; it is a guard. The engine of main and of #412 gives these totals (runs 51708753796 and 51717207457). The excluded import of the third row is played too (`exclude.txt` of the trial branch of #412, run 51715616381): 200.00, 100.00 after the exclusion, 200.00 after its undo. An exclusion before the bank sends the old purchase gives 100.00, and 200.00 when it comes.

### 1.8 Known limits: a purchase that moves to another account and back, and a move after a wrong answer (R)

Pinned as they are today, named as limits. The three histories are in `histories/part14.txt` (32 totals). The first has only right answers and stays wrong by account (100 and 100, right is 0 and 200). The second is right after both corrections. The third counts 100, right is 200, and the last correction repairs it.

### 1.9 Known limit: two equal purchases of a removed bank that once shared one stored transaction (R, #432)

Pinned as it is today, named as a limit. The histories are X1 and X2 of `histories/part15.txt`, the right totals are in `part15_right.txt`. After the move the two accounts count 0 and 5.00, right is 0 and 10.00. The bank sends both again: 0 and 10.00. The moved one is cancelled first: 0 and 0, right is 0 and 5.00, until the bank sends the other one. The bank's file instead: 0 and 10.00, and it stays 10.00 after a later cancel, right is 5.00, until the import is excluded. Seen on the engine of `main` and of #412 (run 51717207457); there the replaced identifier is set by the test, because only #375 replaces one on a live connection.

## 2. The seven known cases [model running]

Steps and totals from the recorded cases. "Holds" means one account named P1 at connect; "C" is a second account. "P2 replaces P1" and back mean the bank's list changes. All in R.

| Test | Red first | Steps with the total after each | Decisions |
|---|---|---|---|
| `a_feed_the_bank_goes_back_to_changes_and_withdraws_what_the_feed_between_sent`, change (F1) | yes | p 100.00 under P1: 100.00. P2 replaces P1, sends p2 100.00: 100.00. P1 replaces P2, p is 120.00: 120.00. Correct P1 to new: 220.00. Correct back: 120.00 | 13/5, 6/14 |
| the same test, withdrawal (F1) | yes | 100.00. 100.00. P1 replaces P2, withdraws p, buys 30.00: 30.00. Correct P1 to new: 130.00. Back: 30.00 | 13/5, 6/11, 6/14 |
| `a_bank_that_goes_back_and_forth_between_two_feeds_changes_the_purchase_each_time` (F1) | yes | 100.00. 100.00. P1 returns, 110.00: 110.00. P2 returns, 120.00: 120.00. P1 returns, 130.00: 130.00 | 6/14 |
| `a_replaced_feed_belongs_to_its_account_also_after_its_newest_purchase_moved_away` (F2) | yes | x 100.00 under P1: 100.00. The bank moves x to C: 100.00. P2 replaces P1, one update holds 30.00 under P1 and 30.00 under P2: 130.00 | 13/5, 6/14 |
| `a_returned_identifier_after_a_withdrawal_and_a_reconnect_corrects_there_and_back` (hole 1a) | yes | p 100.00: 100.00. p withdrawn: 0.00. P2 replaces P1, p2 100.00: 100.00. P1 returns, l 5.00: 105.00. Remove 1; connection 2 lists Q and continues the account; q 100.00 and ql 5.00: 105.00. Correct Q to new: 210.00. Back: 105.00 | 13/5, 6/14 |
| `a_returned_identifier_after_a_withdrawal_corrects_there_and_back` (hole 1b) | yes | As above up to 105.00. Correct P1 to new: 105.00. Back: 105.00 | 13/5, 6/14 |
| `a_changed_purchase_stays_right_when_the_bank_goes_back_and_the_owner_corrects` (hole 1c) | yes | p 100.00: 100.00. p is 50.00: 50.00. P2 replaces P1, p2 100.00: 150.00. P1 returns, l 5.00: 155.00. Correct P1 to new: 155.00. Back: 155.00 | 13/5, 6/14 |
| `a_withdrawal_under_a_replaced_identifier_ends_the_copy_sent_after_it` (hole 2, run twice: the list names P1 again or not) | yes | 100.00. P2 replaces P1, p2 100.00: 100.00. p withdrawn: 0.00, both runs | 13/5, 6/11 |

The source file lists nine entries: F1 has three, and hole 2 is one case with two runs, so the table has eight rows.

## 3. Races (written in v2)

| Test | File | Red first | Steps and totals | Decision |
|---|---|---|---|---|
| `a_connect_places_its_accounts_by_what_holds_when_it_is_stored` | SI | yes, and must be seen red against a connect that places outside its transaction | A closed account 0000 of a live connection, no purchase. The connect reads "new", then the live connection is removed, then the connect is stored. Digits 0000: it continues the old account, total 0.00. Digits 9999: refused `sign_in_answers_invalid`, nothing stored, total 0.00 | 13/5 |
| `a_connect_stored_after_a_correction_goes_on_in_the_account_that_holds_the_purchases` | R | yes | 20,000.00 in an account of a removed connection. The connect reads "continues it", then the owner corrects the old identifier to another account, then the connect is stored: it goes on in that account. The bank sends the two purchases again: total 20,000.00, all in that account | 13/5 |

## 4. Pause, failed read, rule and answers (written in v2)

| Test | File | Red first | Steps and totals | Decision |
|---|---|---|---|---|
| `a_bank_that_waits_for_an_answer_stores_nothing_and_goes_on_from_its_bookmark_when_answered` | SY | yes | Two banks: 72.10 and 20.00, total 92.10. The first reissues with other digits and sends 10.25: that bank waits, the other adds 5.00, total 97.10, bookmark `cursor-1` kept, the command is named. Answer: total after the sync 107.35, from `cursor-1` | 13/5, 13/8, 25/27 |
| `a_bank_list_that_cannot_be_read_changes_nothing_is_shown_and_is_read_again` | SY | yes | 72.10. A new account sends 10.25, the list fails: 72.10, bookmark kept, failed sync. Next try reads it: 82.35 | 13/5 |
| `the_account_of_a_second_bank_is_new_and_counted_at_once` | R | yes | 20,000.00, a second bank sends 300.00: 20,300.00 (six variants of name, identifier, removed first bank) | 13/5 |
| `an_account_opened_at_a_connected_bank_is_new_and_counted_at_once` | R | yes | 20,000.00 plus 45.00: 20,045.00 | 13/5 |
| `a_bank_connected_again_with_the_same_digits_goes_on_in_the_old_account` | R | yes | 20,000.00, sent again: 20,000.00, category kept | 13/5 |
| `a_bank_connected_again_that_sends_90_days_keeps_what_the_engine_stored_before` | R | yes | 20,000.00, only 5,000.00 sent again: 20,000.00 | 13/5, 23/1 |
| `a_bank_connected_again_with_other_digits_waits_for_one_answer` | R | yes | Waits at 20,000.00. Answer "same": 20,000.00. Answer "new": 40,000.00. No digits, "same": 20,000.00 | 13/5 |
| `a_replaced_identifier_with_the_same_digits_goes_on_in_its_account` | R | yes | 20,000.00, the new identifier sends 42.50: 20,042.50, old pending ended | 13/5 |
| `a_reissued_card_waits_for_one_answer_and_nothing_is_missing_after_it` | R | yes | Waits at 20,000.00. Answer: 20,042.50. The old identifier sends 7.00 later: 20,049.50 | 13/5 |
| `two_unknown_accounts_with_the_same_digits_are_answered_together` | R | yes | 20,000.00, waits. Partial or doubled answers refused. One "same", one "new" (10.00): 20,010.00 | 13/5 |
| `one_unknown_account_with_the_digits_of_two_old_ones_is_asked` | R | yes | 20,000.00; one question with two choices; nothing stored, total 20,000.00 | 13/5 |
| `an_account_beside_the_one_that_goes_on_is_new_without_a_question` | R | yes | 20,000.00 plus 45.00: 20,045.00 | 13/5 |
| `two_real_purchases_of_one_amount_on_one_day_stay_two` | R | yes | 5.00 and 5.00 sent again: 10.00, two counted | 6/6, 13/5 |
| `an_answer_to_a_question_that_is_gone_is_refused_and_the_pause_ends_by_itself` | R | yes | 20,000.00 waits; the list names the old account again; the answer is refused; sync: 20,012.50 | 13/5 |
| `an_answer_is_the_owners_and_what_the_rule_decided_beside_it_is_the_engines` | R | yes | 20,000.00 before and after; batch actor owner, `decided_by` engine | 13/5 |
| `a_purchase_of_an_account_that_nobody_knows_is_refused_and_shown` | R | guard (new input field, so it does not compile there) | 20,000.00 plus 1.00 stored, 9.00 refused: 20,001.00 | 23/36, 13/10 |
| `a_bank_that_changed_its_name_is_known_by_its_identifier` | R | yes | Waits at 20,000.00. Answer "new": 40,000.00. Correct to the old account: 20,000.00 | 13/5 |
| `a_reissued_card_answered_as_new_joins_the_account_whose_identifier_is_gone` | R | yes | Answer "new": 40,000.00. Correction without the list refused; with it: 20,000.00 | 13/5 |
| `a_correction_gives_an_account_back_its_own_digits_and_leaves_no_false_choice` | R | yes | 20,000.00 plus 300.00: 20,300.00 through both corrections | 13/5 |
| `a_correction_there_and_back_keeps_what_the_feed_the_bank_went_back_to_said_last` [model running] | R | yes | Changed case: the corrected account 120.00, after the way back 120.00. Withdrawn case: 30.00 and 30.00 | 6/14 |
| `the_owner_answers_about_a_reissued_card_and_an_answer_that_no_longer_fits_is_refused` | OB | yes | No purchase, total 0.00: three wrong answers change nothing; the right one is one owner batch; a repeat is refused | 13/5, 25 |
| `a_bank_list_that_cannot_be_read_is_said_and_answers_nothing` | OB | yes | Total 0.00, no batch | 13/5 |
| `an_answering_sign_in_asks_about_each_account_the_rule_cannot_place` (replaces the closed-matches sign-in test) | OB | yes | Two questions, nothing stored, total 0.00 | 13/5 |
| `a_connect_asks_about_the_accounts_of_that_bank_that_no_connection_reports` (replaces `closed_matches_are_closed_accounts...`) | SI | yes | Choices only of this bank and not reported by a live connection; total 0.00 | 13/5 |
| `an_answer_may_go_on_in_an_account_with_other_or_no_last_digits` | SI | yes | Accepted, the bank's digits taken; total 0.00 | 13/5 |
| `each_account_with_matches_is_asked_about_and_the_others_are_not` (renamed) | CL | yes | Prompt text only; no purchase, total 0.00 | 13/5 |
| `a_stored_account_that_an_answer_took_is_not_offered_again` | CL | guard | Prompt only, total 0.00 | 13/5 |
| `bank_accounts_asks_about_the_accounts_that_wait_and_sends_all_answers_at_once` | CL | yes | One request with all answers; total 0.00 | 13/5, 25/3 |
| `a_bank_connected_again_that_goes_on_in_its_account_with_the_same_total_passes` | LV | yes | 12.34 and 7.00, sent again, also only one: 19.34, leg passes | 13/4, 26/11 |
| `a_bank_connected_again_that_asks_or_counts_more_fails_the_leg` | LV | yes | Digits 9999, or one purchase more than before: the leg fails; before the reconnect 19.34 | 13/4 |

`an_account_name_from_plaid_is_cleaned_and_cut_like_an_owner_s` only moves to `src/bank_text/tests.rs`.

## 5. Missing in v2: required by ADR-0026 or by the working rule

| Test | File | Red first | Steps and totals | Decision |
|---|---|---|---|---|
| `identifier_changes_count_every_reported_purchase_once` (property test) | R | yes | Random histories of replace, return, remove, reconnect, answer and correct, with equal amounts. With correct answers and never two identifiers of one account sending at once, the total equals the sum of the real purchases as the bank last said, after every step. Two real equal purchases stay two | 26/1 |
| the same histories, journal check | R | yes | After every step each changed account, link and transaction has its journal entry in the same batch; totals as above | 26/3 |
| `the_owners_undo_refuses_an_answer_about_a_bank_account_and_names_the_command` | R | yes | 20,000.00, answer "continues", sync 12.50: 20,012.50. Undo of the answer's batch is refused and names the command: 20,012.50 | 26/2, 13/5 |
| `a_second_answer_changes_nothing` | R | yes | 20,000.00, answer "new". The same answer again is refused `sign_in_answers_invalid`, no batch: 20,000.00 | 26/10 |
| `a_withdrawal_reads_the_banks_list_and_a_failed_read_keeps_the_purchase` [model running] | SY | yes | 72.10. An update only withdraws it, the list fails: 72.10, bookmark kept. Next try: 0.00 | 13/5 |
| `an_account_name_a_sync_reads_is_cleaned_and_cut` | SY | yes | A new account whose listed name has a zero-width character and more than 40 characters, 10.25: stored cleaned and cut, total 10.25 | 26/5, 8/4 |
| `an_agent_cannot_answer_about_a_bank_account` (skip if the authorization table already calls this path) | OB | yes | Refused, no batch, total 0.00 | 26/6 |

## 6. Coverage of ADR-0026 decisions 1 to 12

| Decision | Covered by |
|---|---|
| 1 duplicate matching property | Section 5, first test. v2 has none for the new route |
| 2 undo | Section 5, undo refusal |
| 3 journal | Section 5, journal check; the `decided_by` and field-list assertions in section 4 |
| 4 amount parsing | Not touched |
| 5 text cleaning | Section 5, name read by a sync |
| 6 authorization | The answer uses the operation of #329; section 5 if the table does not reach it |
| 7 upgrades | Not touched: no schema change |
| 8 backup and restore | Not touched: only the input of one test changes |
| 9 SQL | Every new statement is reached by sections 3 and 4; confirm with coverage |
| 10 repeated writes | Section 5, second answer; the OB repeat |
| 11 recorded responses and Sandbox | SY and OB use recorded replies; LV and the Sandbox workflow for the reconnect leg |
| 12 no real data | The existing helpers: temporary folder, own port |

## 7. Existing tests whose input or expected value changes

The table is in `expect375.md` (ADR-0013 decision 5 is the reason for each row; IM and the restore and sign-in tests change input only). It was made before the rule that a withdrawal also reads the list, so it is incomplete: every existing sync test that serves a fixed list of replies and withdraws a purchase now needs one `/accounts/get` reply. Its statement that no total of an existing test changes is not verified under the working rule.

## 8. Not covered on purpose

A replaced identifier that withdraws a purchase which a removed connection also reported (`rejected/f3`) is a known limit, not built. Its tests are in `rejected/f3/danger_tests.rs.txt` and are not part of this list.
