# Record changes of #375

Every quote under Old was checked word for word in #412's head 1fe0183 on 2026-12-25 (script `quotes.py`). Check it again after #412 and #436 are merged. Parts marked [model running] wait for the last runs. Text marked **[model running]** depends on the working rule that is still being tried. DATE is the day of the merge. Fragments of docs375.py are widened to whole sentences.

## docs/decisions/0006-duplicate-removal.md

### 1. (docs375.py, changed here) **[model running]**

Old:

> An identifier is an earlier name of another one of the same connection only when every feed that ever sent it is older than every feed that sent the other.

New:

> An identifier is an earlier name of another one of the same connection only when every feed that ever sent it is older than every feed that sent the other. A feed is as old as the moment an account last began to name it, and a feed that no account ever named is as old as its first report. For example, the bank replaces the identifier P1 with P2, both report one purchase of 100.00, and then the bank goes back to P1 and corrects the purchase to 120.00: P1 is the newer feed now, the report of P2 goes along, and 120.00 is counted.

Reason: The age of a feed decides which of two identifiers is the earlier name; a feed named again is the newest.

### 2. (docs375.py)

Old:

> When Plaid still sends a correction under the replaced feed's identifier, no row names that identifier, so it is an account the engine does not know: [ADR-0013](0013-bank-client-and-connecting-a-bank.md) decision 5 decides which row it belongs to. When the bank's account list does not name that account either, the corrected transaction is refused and shown ([ADR-0023](0023-data-model-and-money-rules.md) decision 36), and what the engine already stored stays as it was.

New:

> When Plaid still sends a purchase or a correction under the replaced feed's identifier, no row names that identifier. When the bank's account list names it, it is an account the engine does not know, and [ADR-0013](0013-bank-client-and-connecting-a-bank.md) decision 5 decides which row it belongs to. When the list does not name it, what it sends belongs to the row that the journal holds for the identifier: the one that named it last, or the one the owner's correction gave it to. Where its purchases are now decides nothing, because the bank can have moved one to another account since. Only when no row ever held the identifier is the transaction refused and shown ([ADR-0023](0023-data-model-and-money-rules.md) decision 36), and what the engine already stored stays as it was.

Reason: A replaced identifier that still sends belongs to the account that last held it, so it is no longer refused.

### 3. Decision 14: nothing else changes

The sentences about the reports of one purchase and about an earlier name stay word for word, as #412 wrote them (checked at 1fe0183). An earlier draft changed them here; it is dropped.

### 4. Decision 11: not here

The sentence for a withdrawal under a replaced identifier ("in the update that replaces it, it is the replaced feed's word and ends only its own report") and the one that a withdrawal is a live feed's word only when that feed's account holds the transaction belong to the pull request of #436, which is merged first.

### Amendment line (added after the last `Amended` line)

> - **Amended:** DATE, what a replaced identifier still sends belongs to the row that the journal holds for it, so it is refused only when no row ever held it, and an identifier that a row names again is the newest one from then on (decision 14), and the limit of equal purchases names the second way in and the cancelled purchase (decision 11) ([#375](https://github.com/quiet-node/bagang/issues/375))

## docs/decisions/0013-bank-client-and-connecting-a-bank.md

### 1. (docs375.py)

Old:

> It covers what runs with no person present: creating a sign-in session, storing a connection from a token that the Sandbox issues without the hosted page, a first sync, a pending transaction that posts, a sync after a restore of a backup made before it posted, which must count every purchase once, the report that a connection needs repair after Plaid's Sandbox resets the login, and creating the repair session.

New:

> It covers what runs with no person present: creating a sign-in session, storing a connection from a token that the Sandbox issues without the hosted page, a first sync, a pending transaction that posts, a sync after a restore of a backup made before it posted, which must count every purchase once, the report that a connection needs repair after Plaid's Sandbox resets the login, creating the repair session, and the same bank removed and connected again, which must go on in the stored accounts with the same total.

Reason: Decision 4 must list the reconnect leg of the Sandbox run (criterion 10).

### 2. (docs375.py)

Old:

> This is a known gap: such a sign-in looks like one at another bank, so the engine finds no unsupplied account there and counts its accounts as new. An account can then count twice, and the command that corrects a decision does not help, because it changes only rows of one bank.

New:

> This is a known gap: such a sign-in looks like one at another bank, so the engine finds no unsupplied account there and counts its accounts as new. The rule below and the command that corrects a decision tell banks apart in the same way: a stored account is of this bank only when Plaid gave every connection that ever reported it the institution identifier of this connection, or when its row names this same connection. An account can then count twice, and the command that corrects a decision does not help, because it changes only rows of one bank.

Reason: The rule and the correcting command use one test for the same bank.

### 3. (docs375.py, changed here) **[model running]**

Old:

> When the old identifier belongs to a connection that is still live, because Plaid replaced it, its links to posted purchases stay live and behave as a removed connection's links do (decision 13), and a later withdrawal by it still ends its own link. If that identifier shows up in the bank's account list again, it is an unknown account again and the rule decides.

New:

> When the old identifier belongs to a connection that is still live, because Plaid replaced it, its links to posted purchases stay live and behave as a removed connection's links do (decision 13), and a later withdrawal by it still ends its own link. A purchase it still sends goes to the row that the journal holds for it ([ADR-0006](0006-duplicate-removal.md) decision 14); one sent under an identifier that no row ever held is refused and shown. When it withdraws a purchase in the very update that replaces it, and a removed connection reported that purchase too, the purchase stays counted through the removed connection. If that identifier shows up in the bank's account list again, it belongs to the row that holds its purchases, and no question is asked; when that row already has another account of the bank, the rule decides. An identifier that comes back and is placed in another row than the one that holds its purchases takes those purchases along, exactly as a correction does.

Reason: Says where a replaced identifier's purchases go, and what happens when the identifier comes back.

### 4. (docs375.py)

Old:

> When every undecided account of the bank has an answer, the pause ends and a sync starts at once from the kept bookmark.

New:

> All undecided accounts of a bank are answered together, in one owner batch, so an answer never turns the next question into a decision of the engine. Then the pause ends and a sync starts at once from the kept bookmark; an answer given while a sync of that bank is running can wait for the next try, 15 minutes at most. An answer that no longer fits, because the bank's list changed since the question, is refused and changes nothing.

Reason: Answers are taken all at once, and an answer that no longer fits is refused.

### 5. (docs375.py)

Old:

> All of it is one database transaction and one journaled owner batch, and nothing is asked from the bank.

New:

> All of it is one database transaction and one journaled owner batch. The bank is asked for its list of accounts only, never for purchases: the list says which stored account no live connection reports any more. When the list cannot be read, the command says so, takes no answer, and still corrects by what is stored.

Reason: The command now reads the bank's account list (never purchases).

### 6. (docs375.py)

Old:

> When Plaid has not named a bank, the owner can choose only a new account, or a row that this same bank account belonged to before, so the way back stays open.

New:

> When Plaid has not named a bank, the owner can choose only a new account, a row of this same connection whose identifier the bank's list no longer names, or a row that this same bank account belonged to before, so the way back stays open.

Reason: A row whose identifier the list no longer names can be chosen.

### 7. (docs375.py)

Old:

> Every decision is journaled, with who made it: the engine or the owner.

New:

> Every decision is journaled, with who made it: the engine or the owner. The batch names the actor, and a decision the engine made inside an owner's batch, as at a connect, is marked as the engine's.

Reason: Criterion 7: the engine's decisions inside an owner batch are marked.

### 8. (docs375.py)

Old:

> **Build order.** Built already: links that name their feed ([#325](https://github.com/quiet-node/bagang/issues/325)), file import and accounts made by hand switched off ([#324](https://github.com/quiet-node/bagang/issues/324)), the refusal of a second sign-in ([#326](https://github.com/quiet-node/bagang/issues/326)), never stranding a finished sign-in ([#285](https://github.com/quiet-node/bagang/issues/285)), and the end of the duplicate mark ([#371](https://github.com/quiet-node/bagang/issues/371)). The command that corrects ([#329](https://github.com/quiet-node/bagang/issues/329)) is built too, so that a decision can be put right before the engine makes more of them. Next comes the rule, at a connect and in a sync, with the pause and its answer ([#375](https://github.com/quiet-node/bagang/issues/375)). Both are merged before the first real bank is connected.

New:

> **Build order.** Built already: links that name their feed ([#325](https://github.com/quiet-node/bagang/issues/325)), file import and accounts made by hand switched off ([#324](https://github.com/quiet-node/bagang/issues/324)), the refusal of a second sign-in ([#326](https://github.com/quiet-node/bagang/issues/326)), never stranding a finished sign-in ([#285](https://github.com/quiet-node/bagang/issues/285)), the end of the duplicate mark ([#371](https://github.com/quiet-node/bagang/issues/371)), the command that corrects ([#329](https://github.com/quiet-node/bagang/issues/329)), and the rule, at a connect and in a sync, with the pause and its answer ([#375](https://github.com/quiet-node/bagang/issues/375)).

Reason: The rule is built.

### 9. (docs375.py)

Old:

> - Until [#375](https://github.com/quiet-node/bagang/issues/375), a connect asks only about closed accounts of the bank with the same last digits and makes every other account new, and a sync refuses a purchase for an account the engine does not know, so that purchase is not in the total ([ADR-0023](0023-data-model-and-money-rules.md) decision 36).

New:

> (deleted)

Reason: The interim behavior ends, so the sentence is deleted.

### 10. (docs375.py, changed here)

Old:

> When the bank's account list does not name that account either, the transaction is refused and shown with the reason `unknown_account` ([ADR-0023](0023-data-model-and-money-rules.md) decision 36); once [#375](https://github.com/quiet-node/bagang/issues/375) is built, no other transaction is refused for that reason.

New:

> When the bank's account list does not name that account either, and no account ever held its identifier, the transaction is refused and shown with the reason `unknown_account` ([ADR-0023](0023-data-model-and-money-rules.md) decision 36); no other transaction is refused for that reason.

Reason: Only an identifier that no account ever held is refused. The code asks which account held it, not whether it linked a purchase.

### 11. (new, not in docs375.py) **[model running]**

Old:

> In a sync, the engine reads the bank's account list when it meets an identifier it does not know, before it stores anything, and decides in the database transaction that stores the update.

New:

> In a sync, the engine reads the bank's account list when an update names an identifier it does not know or withdraws any purchase, before it stores anything, places the unknown accounts first, and decides in the database transaction that stores the update.

Reason: Working rule: a withdrawal alone can be the first sign that the bank went back to an earlier identifier.

### 12. (new, not in docs375.py) **[model running]**

Old:

> The engine reads a connection's account list at a connect, when a sync meets an account it does not know (decision 5),

New:

> The engine reads a connection's account list at a connect, when a sync meets an account it does not know or an update withdraws a purchase (decision 5),

Reason: Same rule. This is the start of a sentence; its rest does not change.

### 13. (new, not in docs375.py): two known limits

Old:

> That is the price of keeping old purchases and their categories.

New:

> That is the price of keeping old purchases and their categories. Two more purchases stay counted after the bank cancelled them. The first: a removed connection and a later one both reported a purchase, a repair then gave the later connection's account a new identifier, and the bank withdraws the purchase under the old identifier only. The same message comes when the purchase is real and the bank is about to send it again under the new identifier, so the engine keeps it. The second: two connections were open at the same time and both reported a purchase, one of them reported the cancellation, and the owner removed the other before it synced again. In both cases the total is too high, never too low.

Reason: By the owner's decision of 2026-12-24, the engine does not end the older report in the first case. The second case is the same on main; the sentence before covers only what the bank withdrew while a connection was gone, not a withdrawal that came before the removal.

### 15. (new, not in docs375.py): what a correction repeats, and what it refuses

Old:

> the engine repeats what the feeds of both rows said, in the order it was said ([ADR-0006](0006-duplicate-removal.md) decision 14).

New:

> the engine repeats what the feeds of both rows said, in the order it was said ([ADR-0006](0006-duplicate-removal.md) decision 14). When one update withdrew a purchase under several identifiers of one bank account, it is withdrawn once: through the feed whose row held the purchase, and when that does not decide it, through a feed that a row still names. A correction that would repeat the reports of an identifier that the bank replaced twice or more, or took back, is refused and changes nothing, because the reports do not say for certain which of them is the bank's last word. For example, the bank replaces P1 with P2 and later lists P1 again: the row of P1 can then no longer be corrected, and the refusal says so.

Reason: By the decision of 2026-12-24. A purchase withdrawn twice in the repeat ended an equal purchase too. A refusal leaves the totals as they were; without it a corrected total could be too low.

### 16. (new, not in docs375.py): one row never stands for two accounts

Old:

> One row never stands for two accounts of one connection, also after that connection was removed, because two equal purchases, one of each, would count once there.

New:

> One row never stands for two accounts of one connection that the bank ever listed at the same time, also after that connection was removed or one of the two was replaced, because two equal purchases, one of each, would count once there. A bank that lists the old and the new identifier of one account together is refused the same way: that account can count twice, never too little, and the refusal says so.

Reason: The engine reads from the journal which identifiers were named at the same time, so a replaced one no longer slips through.

### 14. (new, not in docs375.py): ADR-0006, the paragraph "A limit" under decision 11

Old:

> For the same reason, when a bank account gets a new identifier and the bank never sends its earlier purchases again, a new purchase equal to an earlier one of that day is taken for that earlier one, and is not counted.

New:

> For the same reason, when a bank account gets a new identifier and the bank never sends its earlier purchases again, or has not sent them yet, a new purchase equal to an earlier one of that day is taken for that earlier one, and is not counted. There are two ways in: the bank is removed and connected again, or the bank gives the account a new identifier on a connection that stays live. For example, the bank reports a purchase of 100.00, the account gets a new identifier, and the bank sends another purchase of 100.00 of the same date: the total is 100.00 until the bank sends the first one again, and then 200.00. If the bank cancels the second purchase before that, the first one is not counted either, and the total is 0.00 until the bank sends the first one again. If the bank never sends it, only an import of the bank's file counts it.

Reason: The old sentence covers only a bank that never sends the earlier purchases again. The total is also too low between two updates, and #375 adds the second way in. The cancel was played on the engine of `main` (run 51717207457, L1). DRAFT: the merge waits for the owner's yes.

### Amendment line (added after the last `Amended` line)

> - **Amended:** DATE, the engine decides which stored account an account it does not know belongs to, at a connect and in a sync, and asks the owner only when it cannot know; undecided accounts are answered together, and a replaced identifier's later purchases go to the row it last supplied (decisions 4, 5 and 10), the list is also read when an update withdraws a purchase, and an identifier that comes back takes its purchases along (decisions 5 and 12) **[model running]** ([#375](https://github.com/quiet-node/bagang/issues/375))

## docs/decisions/0023-data-model-and-money-rules.md

### 1. (docs375.py, changed here)

Old:

> A transaction in US dollars is refused for one of three reasons: its amount has more than two decimal places (decision 24), it cannot be read, or it can be read but is for an account that neither the engine knows nor the bank's account list names.

New:

> A transaction in US dollars is refused for one of three reasons: its amount has more than two decimal places (decision 24), it cannot be read, or it can be read but is for an account that neither the engine knows nor the bank's account list names, and whose identifier no account ever held.

Reason: Same as ADR-0013 decision 10.

### 2. (docs375.py)

Old:

> Until that is built ([#375](https://github.com/quiet-node/bagang/issues/375)), a sync does not read the list, and a readable transaction for any account the engine does not know is refused for the third reason. Refusals stored before then stay visible until the bank's latest word resolves them.

New:

> Refusals stored before that rule was built ([#375](https://github.com/quiet-node/bagang/issues/375)) stay visible until the bank's latest word resolves them.

Reason: The interim behavior ends.

### Amendment line (added after the last `Amended` line)

> - **Amended:** DATE, a sync reads the bank's account list when it meets an account the engine does not know, so a transaction is refused for its account only when the list does not name it and no account ever held its identifier (decision 36) ([#375](https://github.com/quiet-node/bagang/issues/375))

## docs/decisions/0025-operation-contract.md

### 1. (docs375.py)

Old:

> It names each bank that waits for an answer about an account, since when, with the command that answers (built by [#375](https://github.com/quiet-node/bagang/issues/375)).

New:

> A bank that waits for the owner's answer about an account says so in its current error, with the command that answers; its last successful update tells since when nothing new came from it.

Reason: No new stored field: the current error and the last success carry what was promised.

### Amendment line (added after the last `Amended` line)

> - **Amended:** DATE, a bank that waits for an answer about an account says so in its current error, with the command that answers (decision 27) ([#375](https://github.com/quiet-node/bagang/issues/375))

## docs/prd/product-requirements.md

### 1. (docs375.py)

Old:

> The rule on which stored account a bank's account belongs to ([ADR-0013](../decisions/0013-bank-client-and-connecting-a-bank.md) decision 5) is built in this order, now that the duplicate mark is gone ([#371](https://github.com/quiet-node/bagang/issues/371)) and the command that corrects a decision is built ([#329](https://github.com/quiet-node/bagang/issues/329)): the rule at a connect and in a sync, with the pause and its answer ([#375](https://github.com/quiet-node/bagang/issues/375)). It is merged before the first real bank is connected.

New:

> The rule on which stored account a bank's account belongs to ([ADR-0013](../decisions/0013-bank-client-and-connecting-a-bank.md) decision 5) is built, at a connect and in a sync, with the pause and its answer ([#375](https://github.com/quiet-node/bagang/issues/375)) and the command that corrects a decision ([#329](https://github.com/quiet-node/bagang/issues/329)).

Reason: The rule is built.

## docs375.py: what no longer holds

All 16 replacements still match #412's docs exactly once. Under the working rule these need a change before the script is run:

- ADR-0006, first pair (age of a feed): reworded above.
- ADR-0013, the pair about continuing an account: the sentence about taking purchases along is missing.
- ADR-0013 decision 10 and both ADR-0023 wordings say "never linked a purchase"; the rule asks whether an account ever held the identifier. Reworded above, also in the ADR-0023 amendment line.
- The script has no replacement for ADR-0006 decision 14 (which report goes along, replay order) or for reading the list on a withdrawal (ADR-0013 decisions 5 and 12). Added above.

## Checked and left as they are

PRD "Accounts" paragraph, ADR-0023 decision 1, ADR-0024, ADR-0025 decision 3, ADR-0008, README.md, SECURITY.md and skills/bagang/SKILL.md were searched for the changed behavior; no sentence was found that #375 makes wrong. The dated files in docs/audit/ are not changed.

## Open, not written here

A replaced identifier that withdraws a purchase which a removed connection also reported (`rejected/f3`): ADR-0006 decision 11 ("a later withdrawal by the replaced feed ends its own link") and ADR-0013 decision 5 change only if the owner approves that rule.

## Harness and gate paths (not in this pull request, ADR-0021 decision 15)

`.github/required-tests.txt`: rows for the new property test and other new required tests go in a later pull request that changes harness paths only (ADR-0026). None of its 17 rows names a test that #375 renames or removes.
