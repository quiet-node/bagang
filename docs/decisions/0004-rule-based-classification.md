# ADR-0004: Rule-based classification with agent handling of unknowns

- **Status:** Accepted
- **Date:** 2026-11-30
- **Amended:** 2026-12-06, rule matching, corrections, undo of a rule, overview lines, and category kinds settled, rules run after a pending category carries over, the work queue defined ([foundation audit](../audit/2026-12-06-foundation-audit.md))
- **Amended:** 2026-12-08, undo of a rule's category after a correction or a merge reaches the transactions the rule classified later (readiness audit, finding U1)
- **Amended:** 2026-12-08, an undo that would restore a category merged away since is refused with `category_merged` (readiness audit, finding U1)
- **Amended:** 2026-12-11, a walk back to a category a rule out of force set returns the transaction to the work queue; two merges undone in either order give a rule the same category ([#164](https://github.com/quiet-node/bagang/issues/164))
- **Amended:** 2026-12-11, the kind of a category that another category is merged into does not change while that merge stands (issue #159)
- **Amended:** 2026-12-22, the reports of a held account are not in the work queue, and the overview gives no single total while anything is held ([ADR-0023](0023-data-model-and-money-rules.md) decision 1; decisions 2 and 8) ([#323](https://github.com/quiet-node/bagang/issues/323))
- **Amended:** 2026-12-23, by the owner's decision in chat on 2026-12-23 no account or purchase is held, so the work queue and the overview have no rule for one ([ADR-0013](0013-bank-client-and-connecting-a-bank.md) decision 5; decisions 2 and 8) ([#376](https://github.com/quiet-node/bagang/issues/376))

## Context

Each imported transaction needs a category. The same merchants recur, so asking an agent to decide every transaction from scratch repeats work, costs tokens, and can give different answers for the same merchant. A correction made once would not be remembered. Version 1 succeeds only if corrections stick.

## Decision

1. **The engine classifies by explicit rules first.** A rule holds a piece of merchant text and a category. It matches a transaction when the transaction's description contains that text, ignoring upper and lower case and treating repeated spaces as one. When several rules match, the rule with the longest text wins; on a tie, the older rule wins. When a transaction arrives with no category, the engine applies the matching rule immediately, without an agent. A posted transaction that replaces a pending one first keeps or takes a category as [ADR-0023](0023-data-model-and-money-rules.md) decision 28 sets out, and rules run only when it still has none.
2. **Unmatched transactions go to a work queue.** Agents take items from the queue and assign categories. The queue lists a transaction when it has no category, is not marked as a duplicate, and has at least one live link ([ADR-0023](0023-data-model-and-money-rules.md) decisions 5 and 29).
3. **A classification becomes a rule only when the caller says so.** Every classification and every correction states whether it applies to this transaction only or to the merchant from now on. There is no default. Only the second creates or changes a rule, so a merchant that sells many kinds of goods can stay without one and keeps returning to the work queue. The caller names the merchant text of the rule. The text is at least 3 characters, counted after repeated spaces are treated as one, and must match the transaction being classified, or the request is refused. Two rules have the same text when their texts are equal, ignoring upper and lower case and treating repeated spaces as one. A second rule with the same text is refused, and the error points to the correct operation.
4. **Existing decisions are sticky.** The classify operation acts only on unclassified transactions and never changes an existing rule. It assigns only categories that already exist; creating a category is a separate operation. It skips and reports any transaction that already has a category. Changing an existing category or rule is a separate, explicit correction operation. A correction states the category it expects to replace, for a transaction or for a rule, and is refused when the current category differs. Two agents therefore cannot overwrite each other's correction, and a correction sent twice is applied once.
5. **Rule changes are journaled.** Creating and changing a rule is recorded in the change journal and can be undone with the undo operation, within the limits of [ADR-0003](0003-change-journal-and-undo.md) decision 8. A rule leaves force only when the batch that created it is undone.
6. **Every classification is explainable.** Each transaction stores which rule or which direct change set its category. The engine can state which rule produced a category, who set that rule, and when.
7. **Undoing a rule undoes what it classified.** When the batch that created a rule is undone, every transaction whose current category was set by that rule returns to the work queue. Transactions whose category was changed directly afterwards are left as they are. A later undo whose walk back through undos that stand reaches a category the rule set returns its transaction to the work queue too, as this undo would have; an undo whose own entry holds that category is refused ([ADR-0003](0003-change-journal-and-undo.md) decision 5). The cost of the undo follows the number of those transactions, not the size of the batch.
8. **Every category has a kind.** A category is spending, income, or transfer. The overview shows spending per category and, beside it, four more lines: income, transfers (total and count), pending (total and count), and uncategorized (total and count). Nothing that is left out of spending is left out silently. Money moved between the owner's own accounts, such as a credit card payment, is classified as a transfer, so it appears in the transfer line and not as spending. A refund is a negative amount and reduces its category. A sorter key can classify into spending and income categories only; a category of the transfer kind needs a full key. The engine ships with a starter set of categories covering all three kinds.
9. **No opaque model inside the engine.** The engine holds knowledge only as visible, editable rules. Inference stays in the agent, which proposes; the engine records and applies.
10. **A new rule sorts the work queue.** Creating a rule also classifies every matching transaction in the work queue, in the same journal batch, and the response says how many.
11. **A corrected rule carries its transactions.** Correcting a rule re-points the transactions that rule classified to the new category, in the same journal batch. Transactions classified directly are left alone. An undo of the correction that restores the rule's category also moves back every transaction whose current category was set by that rule, including one the rule classified after the correction, and leaves a transaction whose category was changed directly since. When the rule was changed again after the correction, the rule and its transactions are left as they are and reported. When the category the undo would restore has been merged into another since, the undo is refused with `category_merged` and names the merge to undo first ([ADR-0003](0003-change-journal-and-undo.md) decision 5).
12. **Kind is set on purpose.** Kind is required when a category is created. Two categories of different kinds cannot be merged, and the kind of a category that another category is merged into does not change while that merge stands ([ADR-0009](0009-owner-approval-for-category-changes.md) decision 7). A merge re-points the rules and transactions of the merged category as journaled entries. Undoing a merge moves back, for each rule whose category the undo restores, every transaction whose current category was set by that rule ([ADR-0003](0003-change-journal-and-undo.md) decision 5). When an earlier merge's undo stands, the category restored on the rule is the one that earlier merge replaced, so two merges undone in either order give the rule and its transactions the same category. Changing the kind of a category is a category change and needs the owner's approval, like creating, renaming, and merging ([ADR-0009](0009-owner-approval-for-category-changes.md)).

## Alternatives considered

- **Agent classifies every transaction.** Simple to build, but non-deterministic for repeated merchants, more expensive, and unable to retain corrections.
- **A learned classifier inside the engine.** Could generalize further, but its decisions cannot be inspected, edited, or undone as rules can, which conflicts with the product's safety goal.
- **The overview leaves transfers out.** This was the first choice for decision 8. It was dropped because a transaction classified as a transfer would vanish from the overview, so spending could be hidden without anyone seeing it.

## Consequences

- Known merchants are classified deterministically and at no agent cost. Agent effort is spent only on new or unusual transactions.
- Matching on contained text tolerates short or truncated bank descriptions. Short text can match more than intended, so the text has a minimum length and the longest match wins.
- One rule can change many transactions in one batch. The response says how many, and one undo reverses it.
- Rule quality determines accuracy. This matching is the version 1 default and is revisited with the accuracy measured on real data before investing in richer rules.

## Later work

- Rules that use more than the merchant, such as amount ranges.
- Confidence levels that route uncertain classifications to the owner.
- Suggestions drawn from patterns in the owner's history.
