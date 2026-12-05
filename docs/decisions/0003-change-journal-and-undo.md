# ADR-0003: Change journal with batch undo

- **Status:** Accepted
- **Date:** 2026-11-30

## Context

Agents change data while the owner is not watching. The owner needs to answer two questions afterwards: what exactly did an agent change, and how is it put back. Correcting a single wrong value by setting the right one is enough in simple cases. It fails when many values with different earlier contents are overwritten at once, for example when an agent relabels transactions the owner had labeled by hand, or merges two categories. The earlier values cannot be reconstructed after the fact.

## Decision

The engine keeps a change journal next to its normal tables.

1. **Every change is journaled by the engine.** Each entry records the time, the acting agent, the batch, the affected record and field, the old value, and the new value. Entries are compact structured rows; readable text is produced only for display. The journal entry and the change it describes are written in the same database transaction.
2. **Nothing is erased.** Journal entries are never updated or deleted. A correction or an undo is a new entry that refers to the earlier one.
3. **Bank facts are frozen.** Data received from a bank, such as amount, date, and description, cannot be changed by any client. Agents and the owner change only what is layered on top, such as the category. Only the bank data provider changes bank facts. When the provider replaces a pending transaction with its posted version, the engine links the two and carries the category over. When the provider corrects a transaction, the engine applies the correction. When the provider removes a transaction, the engine marks it removed and stops counting it; the row is kept. Provider changes are journaled like any other change.
4. **Every change belongs to a batch.** A batch is one task and is applied atomically. A single change is a batch of one, so one mechanism covers both cases.
5. **Undo works on a batch.** Undo restores the old value of each entry in the batch and is itself journaled as a new batch. If a record was changed again after the batch, that record is left as it is and reported, so newer work is never overwritten silently. Each call undoes exactly one batch. An undo is a batch like any other, so it can be undone in turn. Undo is refused when later records depend on what it would remove, such as a category that has since received transactions.
6. **Refused attempts are recorded in the access log.** An action the engine refuses is recorded with the agent and the reason. It goes to the access log, not the journal, so a client that repeats refused requests cannot grow the permanent record.
7. **Reads are recorded in a separate access log.** Each entry records the time, the acting agent, what was requested, and how many records were returned. The access log is kept apart from the change journal because it has a different shape (no old or new value), a much higher volume, and a different lifetime: old access entries may be trimmed, while journal entries are permanent. A combined, time-ordered view of both is offered for display.

There is no point-in-time restore in version 1.

## Alternatives considered

- **Plain action log without old values.** Shows that something happened but cannot restore it.
- **Event sourcing.** State is derived only by replaying events. It constrains every later design choice and is costly to adopt or leave, for benefits this workload does not need.
- **CRDT message log.** Designed to merge edits from many devices. The engine has a single writer.
- **SQLite session extension.** Records and inverts changesets, but as opaque binary data without the acting agent or the reason.
- **A hash-chained seal on the journal.** It would make later alteration detectable, but agents never reach the journal, and anyone with access to the database file could recompute the chain. It protects against no one until the latest hash is kept outside the machine, which suits a hosted offering and can be added then.
- **Database branching per task.** A full copy per agent task is heavy for a workload of a few hundred rows.

## Consequences

- Recording a change costs one additional small write. Reads of current state are unaffected.
- Undo costs time proportional to the size of the batch only.
- Storage grows with the number of changes: under 1 MB a year for a typical user at about 100 bytes per entry, and roughly 290 MB over 20 years for a very heavy user.
## Open items

- How long access log entries are kept before trimming.
- Which actions, if any, require a preview before they run.
