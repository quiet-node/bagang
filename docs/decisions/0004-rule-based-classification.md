# ADR-0004: Rule-based classification with agent handling of unknowns

- **Status:** Accepted
- **Date:** 2026-11-30

## Context

Each imported transaction needs a category. The same merchants recur, so asking an agent to decide every transaction from scratch repeats work, costs tokens, and can give different answers for the same merchant. A correction made once would not be remembered. Version 1 succeeds only if corrections stick.

## Decision

1. **The engine classifies by explicit rules first.** A rule maps a merchant to a category. When a transaction arrives, the engine applies a matching rule immediately, without an agent.
2. **Unmatched transactions go to a work queue.** Agents take items from the queue and assign categories.
3. **A classification becomes a rule only when the caller says so.** Every classification and every correction states whether it applies to this transaction only or to the merchant from now on. There is no default. Only the second creates or changes a rule, so a merchant that sells many kinds of goods can stay without one and keeps returning to the work queue.
4. **Existing decisions are sticky.** The classify operation acts only on unclassified transactions and never changes an existing rule. It assigns only categories that already exist; creating a category is a separate operation. It skips and reports any transaction that already has a category. Changing an existing category or rule is a separate, explicit correction operation.
5. **Rule changes are journaled.** Creating, changing, and removing a rule is recorded in the change journal and can be undone like any other change.
6. **Every classification is explainable.** Each transaction stores which rule or which direct change set its category. The engine can state which rule produced a category, who set that rule, and when.
7. **Undoing a rule undoes what it classified.** When a rule is undone, the transactions that rule classified return to the work queue. Transactions whose category was changed directly afterwards are left as they are.
8. **Every category has a kind.** A category is spending, income, or transfer. The overview counts only spending categories, shows income separately, and leaves transfers out, so money moved between the owner's own accounts, such as a credit card payment, is not counted as spending. A refund is a negative amount and reduces its category. The engine ships with a starter set of categories covering all three kinds.
9. **No opaque model inside the engine.** The engine holds knowledge only as visible, editable rules. Inference stays in the agent, which proposes; the engine records and applies.

## Alternatives considered

- **Agent classifies every transaction.** Simple to build, but non-deterministic for repeated merchants, more expensive, and unable to retain corrections.
- **A learned classifier inside the engine.** Could generalize further, but its decisions cannot be inspected, edited, or undone as rules can, which conflicts with the product's safety goal.

## Consequences

- Known merchants are classified deterministically and at no agent cost. Agent effort is spent only on new or unusual transactions.
- Rule matching must tolerate short or truncated bank descriptions.
- Rule quality determines accuracy. Accuracy is measured on real data before investing in richer rules.

## Later work

- Rules that use more than the merchant, such as amount ranges.
- Confidence levels that route uncertain classifications to the owner.
- Suggestions drawn from patterns in the owner's history.
