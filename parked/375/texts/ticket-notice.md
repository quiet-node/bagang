## Type

feat

## Goal

The owner is warned, in the overview as in the accounts and sync status, that the total of a bank account with a new identifier can be too low.

## Why

A bank account gets a new identifier in two ways:

1. The bank is removed and connected again. This can happen today.
2. The bank gives the account a new identifier on a connection that stays live. Plaid's documentation says: "If this happens a new `account_id` will be assigned to the account." This way opens with #375.

When a bank account gets a new identifier and the bank has not sent its earlier purchases again, a new purchase with the same amount and date as an earlier one is taken for that earlier one, and is not counted. If the bank then cancels the new purchase before it has sent the earlier one again, the earlier one, which was counted before, is missing too. Both are right again as soon as the bank sends the earlier purchase. If it never does, only an import of the bank's file brings the total back. ADR-0006 records this limit. Bagang cannot see that the bank has sent everything, and the facts it stores are the same as after any other new identifier. So the warning cannot name the case. It can only appear each time an account gets a new identifier.

## Who uses it

The owner, and any agent that reads the overview for the owner. Today the owner sees a total that is too low and gets no sign of it. With this change the owner reads: "This account got a new number at the bank. Until the bank has sent everything again, the total can be too low. If a purchase of a day is missing, import the bank's file of that day. Do not import a file when nothing is missing: its rows stay counted, also when the bank later changes or cancels a purchase, until you exclude the import."

## Usage example

Counted by hand:

1. The bank reports a purchase of 100.00. The total is 100.00.
2. The bank is removed and connected again. The warning appears.
3. The bank sends another purchase of 100.00 of the same date. The total is 100.00. The right total is 200.00.
4. The bank sends the first purchase again. The total is 200.00. The warning stays until the owner confirms it.

The same up to step 3, and then the bank cancels the new purchase before it sends the first one again: the total is 0.00, and the right total is 100.00. An import of the bank's file of that day, which holds the first purchase, brings it to 100.00, and it stays 100.00 when the bank sends that purchase again.

Why the text warns against a file that is not needed: up to step 3, the owner imports a file with both purchases, and the total is 200.00, which is right. Then the bank cancels the new purchase. The total stays 200.00, and the right total is 100.00, until the owner excludes the import.

## Acceptance criteria

- The overview, and the accounts and sync status, carry the warning for an account that goes on under a new identifier after its bank was removed and connected again.
- They carry the same warning for an account that goes on under a new identifier on a connection that stays live. This half needs #375.
- An identifier that the account had before and that comes back gives the warning too.
- The warning is there from the update or the connect that gives the account the new identifier, and it survives a restart, and a backup that is restored.
- The warning ends when the owner confirms it with a command on the owner channel. The confirmation is journaled. An agent cannot confirm it.
- A second new identifier after a confirmation gives the warning again.
- An account that never got a new identifier has no warning.
- The warning says when a file import helps, that a file is imported only when a purchase is missing, and that its rows stay counted until the import is excluded.
- The warning changes no total.
- The warning contains no bank text and no Plaid identifier.
- Tests cover the three examples above with their exact totals and the warning at each step.

## Out of scope

- A rule that counts such purchases differently.
- A question to the owner when an account gets a new identifier.
- An import that Bagang starts or proposes for a named purchase: Bagang cannot know which purchase is missing.

## Size estimate

About 450 added lines without tests. The last warning of this kind (#421) added 309; this one also needs a journaled command that confirms it.

## Depends on

- Nothing for a bank that is removed and connected again.
- #375 for a new identifier on a connection that stays live.
