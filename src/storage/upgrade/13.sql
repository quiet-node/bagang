-- Step 13: the overview's pending line reads the counted predicate without restating it (ADR-0023 decision 29, ADR-0025 decision 4, issue #19).

-- The part of the counted predicate that the pending line shares, written once: not marked as a duplicate, and with at least one live link (decision 5), in either state.
CREATE VIEW live_transactions AS
SELECT transactions.*
FROM transactions
WHERE duplicate_of_id IS NULL
    AND EXISTS (
        SELECT 1 FROM live_transaction_links
        WHERE live_transaction_links.transaction_id = transactions.id
    );

-- The one predicate of what is counted (decision 29): posted, and the shared part above.
DROP VIEW counted_transactions;

CREATE VIEW counted_transactions AS
SELECT * FROM live_transactions WHERE state = 'posted';

-- The overview's pending line: the pending transactions that meet the rest of the predicate.
CREATE VIEW live_pending_transactions AS
SELECT * FROM live_transactions WHERE state = 'pending';
