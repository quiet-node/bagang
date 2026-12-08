# ADR-0003: Change journal with batch undo

- **Status:** Accepted
- **Date:** 2026-11-30
- **Amended:** 2026-12-06, undo limited by channel and to one named batch, actor recorded on each batch, reads and refusals moved to the log file, a provider removal uncounts only a transaction no other live source reports, the pending-to-posted order and undo of a carried category, an approved category change as an owner batch, connection commands not undone ([foundation audit](../audit/2026-12-06-foundation-audit.md))
- **Amended:** 2026-12-06, the field names of a log line (build-readiness audit)
- **Amended:** 2026-12-08, undo of a rule's category after a correction or a merge reaches the transactions the rule classified later (readiness audit, finding U1)

## Context

Agents change data while the owner is not watching. The owner needs to answer two questions afterwards: what exactly did an agent change, and how is it put back. Correcting a single wrong value by setting the right one is enough in simple cases. It fails when many values with different earlier contents are overwritten at once, for example when an agent relabels transactions the owner had labeled by hand, or merges two categories. The earlier values cannot be reconstructed after the fact.

## Decision

The engine keeps a change journal next to its normal tables.

1. **Every change is journaled by the engine.** Each entry records its batch, the affected record and field, the old value, and the new value. Entries are compact structured rows; readable text is produced only for display. The journal entry and the change it describes are written in the same database transaction.
2. **Nothing is erased.** Journal entries are never updated or deleted. A correction or an undo is a new entry that refers to the earlier one.
3. **Bank facts are frozen.** Data received from a bank, such as amount, date, and description, cannot be changed by any client. Agents and the owner change only what is layered on top, such as the category. Only the bank data provider changes bank facts. When the provider replaces a pending transaction with its posted version, the engine links the two in the same write transaction as the update. When the posted version is added as a new transaction, it takes the pending version's category. When the posted copy was linked to a transaction already held, that transaction keeps its category, and the pending version's category fills it only when it has none. Rules run only for a posted transaction that still has no category. A category that carries over is journaled on the posted transaction with what first set it, a rule or a batch ([ADR-0023](0023-data-model-and-money-rules.md) decision 28). When the provider corrects a transaction, the engine applies the correction. When the provider removes a transaction, the engine marks the provider's link removed; the row and its links are kept. The transaction stops being counted only when no other live source still reports it ([ADR-0023](0023-data-model-and-money-rules.md) decisions 5 and 29, [ADR-0006](0006-duplicate-removal.md) decision 11). Provider changes are journaled like any other change. An update from the provider that changes nothing writes no journal entry.
4. **Every change belongs to a batch.** A batch is one task and is applied atomically. A single change is a batch of one, so one mechanism covers both cases. One provider update and one file import are each one batch, written in one transaction. Every batch records the time, the operation that created it, and its actor: an agent key, the owner, or the engine. Batches and journal entries are ordered by an identifier that only grows, not by the clock, which can be set back. In every record, "batch" means a journal batch and nothing else.
5. **Undo works on one named batch.** Undo names one batch by its identifier. It never means "the last batch". Undo restores the old value of each entry in the batch and is itself journaled as a new batch. If a record was changed again after the batch, that record is left as it is and reported, so newer work is never overwritten silently. Each call undoes exactly one batch. An undo is a batch like any other, so it can be undone in turn, within the limits of decision 8. Undo is refused when later records depend on what it would remove, such as a category that has since received transactions. A batch that has already been undone is refused, with the identifier of the batch that undid it, so sending the same undo twice is safe. Undoing a batch that created a rule returns to the work queue every transaction whose current category was set by that rule ([ADR-0004](0004-rule-based-classification.md)). When an undo restores the category of a rule, such as after a correction of the rule or a merge that re-pointed it, every transaction whose current category was set by that rule takes the category restored on the rule, in the undo batch. This reaches a transaction the rule classified after the batch, such as one added by a later sync. A transaction whose category was changed directly since is no longer set by the rule, so it is left as it is. When the rule itself was changed again after the batch, the rule is left as it is and reported, and so are the transactions it set. Undoing a batch also reaches each posted transaction whose current category was carried over from a pending transaction that the batch, or a rule it created, set. The carry-over is journaled with that batch or rule, so it does not count as a later change. That posted transaction gets the category the undo restores on its pending version, unless its category was changed again since ([ADR-0023](0023-data-model-and-money-rules.md) decision 28).
6. **Refused requests are recorded in the log file.** A request the engine refuses is written as a line in the engine's own log file, with the agent and the reason. It is not a database row, so a client that repeats refused requests cannot grow the database.
7. **Reads are recorded in the log file.** Each read is a line in the engine's own log file with the time, the agent, the operation, and how many records were returned. It is not a database row, so a read never waits for the writer. The engine writes its logs to a `logs` folder inside the data folder, one file a day, and keeps 14. No log line holds a key, a token, bank text, or a category name written by an agent; a transaction is named by its identifier. The fields of a log line are named `agent`, `op`, `count`, and `reason`. History shows the change journal only.
8. **Undo is limited by the channel that made the batch.**
   - The agent undo operation accepts only a batch created by an agent change operation: classify, correct, or an earlier agent undo.
   - A batch created by a provider sync is never undone, by anyone. Bank facts stay frozen.
   - A batch created on the owner channel, such as key creation and removal, connecting, repairing, or removing a bank connection, a file import, a duplicate mark, an excluded import, or a restore, can be undone only by an owner command, and only where the record for that command says it can. The batch that applies an approved category change is an owner batch too, whichever path approved it, because the approval is the owner's act ([ADR-0009](0009-owner-approval-for-category-changes.md) decision 5). Key creation, key removal, restore, and connecting, repairing, or removing a connection cannot be undone. A key created by mistake is removed.
   - An undo that would change the category list is a category change. An agent key cannot perform it ([ADR-0009](0009-owner-approval-for-category-changes.md)).

There is no point-in-time restore in version 1. Every agent change operation accepts a preview flag that runs the change and rolls it back, so a preview leaves no journal entry ([ADR-0025](0025-operation-contract.md)).

## Alternatives considered

- **Plain action log without old values.** Shows that something happened but cannot restore it.
- **Event sourcing.** State is derived only by replaying events. It constrains every later design choice and is costly to adopt or leave, for benefits this workload does not need.
- **CRDT message log.** Designed to merge edits from many devices. The engine has a single writer.
- **SQLite session extension.** Records and inverts changesets, but as opaque binary data without the acting agent or the reason.
- **A hash-chained seal on the journal.** It would make later alteration detectable, but agents never reach the journal, and anyone with access to the database file could recompute the chain. It protects against no one until the latest hash is kept outside the machine, which suits a hosted offering and can be added then.
- **Database branching per task.** A full copy per agent task is heavy for a workload of a few hundred rows.
- **An access log in the database, with a combined view.** Decisions 6 and 7 first kept refused requests and reads as rows in a separate access log, trimmed after a time, with a combined time-ordered view of changes and reads. Every read then wrote a durable row through the single writer, and a flood of refused requests grew the database. The log file serves the same purpose without either cost.

## Consequences

- Recording a change costs one additional small write. Reads of current state are unaffected, and a read writes nothing to the database.
- Undo costs time in proportion to the size of the batch, except for a batch that created a rule. Its cost follows the number of transactions whose current category was set by that rule, not the size of the batch. An undo that restores the category of a rule also costs in proportion to the number of transactions whose current category was set by that rule.
- Storage grows with the number of journal entries. A change writes one entry for each field it touches, and an imported transaction is one entry that holds its whole row.
- An agent cannot undo what a provider sync or the owner did, and it cannot undo its way around the owner's approval of category changes.

## Open items

- None.
