-- Step 21: the duplicate mark is gone (ADR-0006 decision 9, issue #371). Every mark that stands ends, so a marked transaction is counted again by its links alone.

-- One engine batch, and only when a mark stands. A step is SQL only, so its batch reads the clock here (ADR-0023 decision 30).
INSERT INTO batches (created_at, actor, operation)
SELECT unixepoch() * 1000, 'engine', 'end_duplicate_marks'
WHERE EXISTS (SELECT 1 FROM transactions WHERE duplicate_of_id IS NOT NULL);

INSERT INTO journal_entries (batch_id, transaction_id, field, old_value)
SELECT (SELECT max(id) FROM batches), id, 'duplicate_of', json(duplicate_of_id)
FROM transactions
WHERE duplicate_of_id IS NOT NULL
ORDER BY id;

UPDATE transactions SET duplicate_of_id = NULL WHERE duplicate_of_id IS NOT NULL;
