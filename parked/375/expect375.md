# Existing test expectations that #375 changes

Version 2, 2026-12-24, fitted to #412 at 4397d1c. Nothing here is committed or compiled. The reason for every row is ADR-0013 decision 5 (the account rule), unless the row names another one.

| Test | Old value | New value | Why |
|---|---|---|---|
| `ops/bank/tests.rs`: the four tests of an answering sign-in (asks, yes, no, answers that do not fit) | A closed account with the same digits 0000 asks one question; the card is not asked about | The fixture is an account of a removed connection with digits 9999; the checking account and the card without digits are both asked about, so the answers name both | The same digits no longer ask. Other or missing digits do. |
| `sign_in/tests.rs`: three tests with the same fixture | Closed account with digits 0000; absolute list of batches | Account of a removed connection with digits 9999; batches compared with the list before the sign-in, because the fixture adds one | Same |
| `storage/sign_in/tests.rs`: `a_reopen_that_does_not_fit...` | Going on in an account with other digits, or with none, is refused | Those two cases are allowed and have their own test; every other case stays refused | The owner may name an account with other digits |
| `storage/sign_in/tests.rs`: `closed_matches_are_closed_accounts...` | Tests `Reader::closed_matches`: closed accounts of the bank with the same digits | Test replaced by `a_connect_asks_about_the_accounts_of_that_bank_that_no_connection_reports` | The function is gone; the rule replaces it. The new test keeps what the old one checked (same bank only, no account of another bank, an unknown bank or a missing institution identifier offers nothing) and adds that no account a live connection reports is offered. The changed part is the digits: other or missing digits are asked about |
| `storage/sign_in/tests.rs`: `a_finished_connect_is_one_owner_batch...` | 3 journal entries | 5: one `decided_by` = `"engine"` entry after each of the two new accounts | Criterion 7: each engine decision is journaled with who made it, and this batch belongs to the owner |
| `storage/sign_in/tests.rs`: `a_closed_account_the_owner_names_is_reopened...` | The field changes and one `bank_account` entry per account; the second account never had a purchase | The same field changes and `bank_account` entries of #412, plus one `decided_by` = `"engine"` per account; the second account holds one purchase that the removed connection reported | Same digits, so the engine decides (criterion 7). The rule offers only accounts that a bank reported |
| `storage/sign_in/tests.rs`, `storage/imports/tests.rs`, `storage/restore/tests.rs`: input of `finish_connect` | A finished decision per account | The bank's list and the owner's answers; in two sign-in tests the closed account is one of a removed connection | Input only, every assertion kept. The rule now runs inside the storing transaction |
| `sync/tests.rs`: syncs of `history_complete.json` | No request to `/accounts/get` | One request to `/accounts/get` per update that names an unknown account; `unknown_account` stays 1 | A sync reads the bank's list first |
| `client/tests.rs`: prompt texts | "closed account" wording | The account's number, name, digits and bank | The accounts offered are no longer only closed ones |
| `plaid/sandbox/tests.rs` | Leg list without `reconnect` | One more line, `LEG reconnect ok` | Criterion 10 |
| `scheduler/tests.rs`: `complete_page()` | The whole of `history_complete.json` | The same page with only the purchases of `account-checking-1` | Input only: a purchase of an unknown account now needs a list, which these tests do not serve |
| `sign_in/tests.rs`: `Setup::poll()` | Serves `first_loading.json`; checks the bank of every connection | Serves an empty page; still checks the bank of every connection, one or two of them | Input, and the list compared with is one longer where the fixture has a removed connection too |
| `storage/imports/tests.rs`: `reconnect()` | The feed is not journaled and the banks have no identifier | The feed is journaled and both connections have one institution identifier | Input only: the same bank now means the same identifier |
| `sync/tests.rs`: `a_poll_stores_the_bank_of_a_connection_that_has_none_once_and_in_the_journal` | The second bank serves `first_loading.json` | It serves an empty page | Input only: this bank has no stored account |
| `storage/sync/tests.rs`: `start_feed` | Only the account row gets the new feed | The journal holds the old and the new feed too, as a connect and a repair leave it | Input only: the account and the age of a feed are read from the journal |

No total, count or sum of an existing test changes.

Expected to stay as they are, to be proven by the first CI run: the `unknown_account` expectations of `storage/sync/tests.rs`, and the tests there that send under a replaced identifier.
