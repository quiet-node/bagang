-- Step 26: a transaction that is not in US dollars is kept as a refusal too (ADR-0023 decisions 25 and 36, issue #598).

-- Such a refusal holds the identifier and the date only, with no amount and no account. SQLite cannot widen a table's checks in place, so the table of step 15 is rebuilt with every row and identifier kept; the journal names refusals by identifier, and the upgrade runner's foreign key check confirms every reference before it commits.
CREATE TABLE refused_transactions_26 (
    id INTEGER PRIMARY KEY,
    provider_connection_id INTEGER NOT NULL REFERENCES provider_connections (id),
    source_identifier TEXT CHECK (source_identifier <> ''),
    provider_account TEXT CHECK (provider_account <> ''),
    amount_text TEXT CHECK (length(amount_text) BETWEEN 1 AND 40 AND amount_text NOT GLOB '*[^0-9.eE+-]*' AND json_valid(amount_text) AND json_type(amount_text) IN ('integer', 'real')),
    posted_date TEXT CHECK (posted_date GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]'),
    reason TEXT NOT NULL CHECK (reason IN ('more_than_two_decimals', 'unreadable', 'unknown_account', 'not_usd')),
    refused_batch_id INTEGER NOT NULL REFERENCES batches (id),
    resolution TEXT CHECK (resolution IN ('readable', 'removed', 'refused_again')),
    resolved_batch_id INTEGER REFERENCES batches (id),
    CHECK ((resolution IS NULL) = (resolved_batch_id IS NULL)),
    CHECK (reason <> 'not_usd' OR (provider_account IS NULL AND amount_text IS NULL))
) STRICT;

INSERT INTO refused_transactions_26 (id, provider_connection_id, source_identifier, provider_account, amount_text, posted_date, reason, refused_batch_id, resolution, resolved_batch_id)
SELECT id, provider_connection_id, source_identifier, provider_account, amount_text, posted_date, reason, refused_batch_id, resolution, resolved_batch_id FROM refused_transactions;

DROP TABLE refused_transactions;

ALTER TABLE refused_transactions_26 RENAME TO refused_transactions;

-- At most one open refusal per identifier and connection.
CREATE UNIQUE INDEX refused_transactions_one_open
ON refused_transactions (provider_connection_id, source_identifier)
WHERE resolution IS NULL AND source_identifier IS NOT NULL;

CREATE TRIGGER refused_transactions_are_never_deleted
BEFORE DELETE ON refused_transactions
BEGIN
    SELECT RAISE(ABORT, 'refused transactions are never deleted');
END;

CREATE TRIGGER refused_transactions_start_open
BEFORE INSERT ON refused_transactions
WHEN NEW.resolution IS NOT NULL OR NEW.resolved_batch_id IS NOT NULL
BEGIN
    SELECT RAISE(ABORT, 'a refused transaction starts open');
END;

CREATE TRIGGER refused_transactions_keep_their_facts
BEFORE UPDATE ON refused_transactions
WHEN OLD.resolution IS NOT NULL
    OR NEW.id IS NOT OLD.id
    OR NEW.provider_connection_id IS NOT OLD.provider_connection_id
    OR NEW.source_identifier IS NOT OLD.source_identifier
    OR NEW.provider_account IS NOT OLD.provider_account
    OR NEW.amount_text IS NOT OLD.amount_text
    OR NEW.posted_date IS NOT OLD.posted_date
    OR NEW.reason IS NOT OLD.reason
    OR NEW.refused_batch_id IS NOT OLD.refused_batch_id
BEGIN
    SELECT RAISE(ABORT, 'a refused transaction keeps its facts and is resolved once');
END;
