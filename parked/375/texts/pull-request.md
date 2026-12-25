Title: feat: decide which stored account an unknown bank account belongs to

Closes #375
Closes #311

## Overview

The engine now decides by itself which stored account a bank account it does not know belongs to, and asks the owner only when it cannot know. It applies when a bank is connected and during every sync.

Without this, a card that comes back under a new identifier can become a second account, so its history counts twice, and the purchases of an account that first appears in a sync are refused, so the total is lower than what the bank reported.

## What changed

- One rule for every account identifier the engine does not know:
  - Exactly one stored account of that bank that no live connection reports has the same last digits, and only one unknown account has them: the unknown account continues it.
  - The bank has no such stored account: the unknown account is new and counted at once.
  - Anything else: the owner is asked whether it is new or which account it continues. Names and Plaid identifiers decide nothing.
- A sync reads the bank's account list before it stores anything, when an update names an unknown account or withdraws a purchase. **[model running]**
- While a question is open, that bank stores nothing and keeps its bookmark. Other banks go on syncing. The status names the command.
- `bagang bank accounts <connection>` shows the open questions and takes the answers, and still changes an earlier decision.
- An identifier that comes back and is placed in another account than the one holding its purchases takes those purchases along. **[model running]**
- The Sandbox workflow removes a test bank and connects it again.
- ADR-0006, ADR-0013, ADR-0023, ADR-0025 and the product requirements describe the behavior.

## How it works

- The decision is made inside the database transaction that stores the update, so a stop at any point neither loses a purchase nor stores one twice.
- All undecided accounts of a bank are answered together. An answer that no longer fits the bank's list is refused and changes nothing.
- An account that continues another keeps its posted purchases and categories. The pending purchases of the old identifier end.
- A replaced identifier that still sends belongs to the account that last held it.
- Reports are replayed in the order they were made. A report counts as the bank's word when the account of its identifier holds the purchase; every other report follows it, as the reports of a removed connection do. **[model running]**
- Two identifiers that accounts of one connection ever named at the same time are never joined into one account, also after one of them was replaced. The refusal says that the account can count twice when the bank listed one account under both.
- The age of an identifier counts from the moment an account last began to name it. **[model running]**
- A failed read of the account list is a failed sync: nothing is stored, it is shown, and it is tried again.
- Every decision is journaled with who made it. There is no new table or column.

Known limits:

- Two accounts of one bank with the same last digits can be listed together while the bank sends the same purchase under both. A 100.00 purchase then counts as 200.00, until the bank stops sending the old one and the owner corrects the decision. The version before this change counts 100.00.
- A bank for which Plaid names no institution looks like another bank when it is connected again, so its accounts are new without a question, and the correction command cannot join them.
- After a bank gives an account a new identifier, a new purchase with the same amount and date as an old one is taken for the old one until the bank sends the old one too. For example, the bank reports 100.00, gives the account a new identifier, and sends another purchase of 100.00 of the same date: the total is 100.00 until the bank sends the first one again, then 200.00. When both come in one update, the total is 200.00 at once. If the bank cancels the second purchase before it sends the first one again, the first one is missing as well: 0.00 where 100.00 is right. If the bank never sends the old one, the total stays too low. Bagang cannot tell this from an ordinary new identifier, because the stored facts are the same. Importing the bank's file of that day counts what is missing. A file is only for a missing purchase: its rows stay counted when the bank later changes or cancels one of them, until that import is excluded. ADR-0006 already records this limit, and it can happen before this change when a bank is removed and connected again. This change adds one way in: a new identifier on a connection that stays live.
- Two equal purchases of a removed bank can count as one. It needs an account identifier that the bank replaced and later took back, then the bank removed and connected again, then one of the two purchases moved to another account. For example, two purchases of 5.00 of one date: the total is 5.00, and 10.00 is right, until the bank sends both again or the owner imports the bank's file of that day. The version before this change counts the same, but an identifier cannot be replaced there without removing the bank. #432 is the ticket for this fault.
- A purchase that moves to another account and back, across replaced identifiers, can stay in the account it came from. The sum over all accounts does not change. When two connections report the purchase, it can also count twice. The version before this change does the same. No repair is known when every answer was right; after a wrong answer, correcting that answer repairs it.
- After a wrong answer, a purchase that moves to another account can take an older equal purchase along, and the total is too low until the owner corrects the answer. For example, two purchases of 100.00 count as 100.00, and as 200.00 after `bagang` corrects the account of that identifier. The version before this change does the same.
- An old report that came back alive with its identifier can stay counted when the bank withdraws the purchase under another identifier: 100.00 too much. The version before this change does the same. No repair is known.
- After a correction, a purchase stays counted in its old account when the bank never withdrew it there under the replaced identifier: 100.00 too much. No repair is known.
- A correction replays only the accounts that share a purchase with the two it names. It does not touch an account outside that set, so a wrong total there stays as it was.
- A purchase that the bank changed or withdrew while it was disconnected can count twice, or stay counted.
- A purchase that a replaced identifier withdraws stays counted when a removed connection also reported it. The version before this change does the same.
- A bank account that was listed under its old and its new identifier together cannot be joined by a correction. It counts twice at worst, never too little.
- After two wrong answers in a row a changed amount can count beside the old one, until three corrections repair it.

## Testing

Planned tests, each checking exact totals:

- A second bank, a new account at a connected bank, and a bank connected again with the same digits, other digits and only 90 days of history.
- A replaced identifier with the same and with other digits, two unknown accounts with the same digits, and two equal purchases that stay two.
- Identifiers that are replaced and come back, with corrections there and back.
- A connect that is stored after the facts it asked about changed.
- The pause, the kept bookmark, a failed read of the list, answers that no longer fit, and the refusal of `bagang undo`.
- A property test over histories of identifier changes: each real purchase is counted once.
- The Sandbox run that connects the same bank again.

Model runs: [table of the new sets, to fill]. In these runs every update is sent in full, so the limit of equal purchases after a new identifier hardly shows in them.

A second simulation sends updates in parts, often and on purpose, so its counts are no estimate for a real bank: a total was too low for a time in 54 of 49,526 histories with a new identifier, and in 19 of 17,682 where an old identifier also came back. The version before this change gives the same counts, and every one of these totals became right when the bank sent all it still had.

Fixed histories played on the engine of `main` and on the one of the correction command (#412), both with the same totals as the model or, for the known limits, as this text says: 4,833 generated histories with a removed bank and a later correction (202,528 totals), and 18 written by hand for the equal purchases after a new identifier (140 totals), 3 for a withdrawal after a wrong answer (17), 2 with an excluded import (21), and 19 for the repair of the two limits by the bank or a file (160).

Results: [to fill]
Coverage: [to fill]
Sandbox run: [to fill]
