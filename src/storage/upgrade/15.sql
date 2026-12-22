-- Step 15: a Plaid transaction the engine refuses is kept as a refusal until the bank's latest word resolves it, so the bookmark never moves past a lost transaction (ADR-0023 decision 36).

-- A refusal holds only what the bank sent that could be read: the identifier, the account, the amount as written when it is shaped as a number (for a transaction for an unknown account, the amount the engine read, with two decimal places), and the date. It holds no description. Its received fields are frozen; only the provider sync stores and resolves one, and each resolution is set once.
CREATE TABLE refused_transactions (
    id INTEGER PRIMARY KEY,
    provider_connection_id INTEGER NOT NULL REFERENCES provider_connections (id),
    source_identifier TEXT CHECK (source_identifier <> ''),
    provider_account TEXT CHECK (provider_account <> ''),
    amount_text TEXT CHECK (length(amount_text) BETWEEN 1 AND 40 AND amount_text NOT GLOB '*[^0-9.eE+-]*' AND json_valid(amount_text) AND json_type(amount_text) IN ('integer', 'real')),
    posted_date TEXT CHECK (posted_date GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]'),
    reason TEXT NOT NULL CHECK (reason IN ('more_than_two_decimals', 'unreadable', 'unknown_account')),
    refused_batch_id INTEGER NOT NULL REFERENCES batches (id),
    resolution TEXT CHECK (resolution IN ('readable', 'removed', 'refused_again')),
    resolved_batch_id INTEGER REFERENCES batches (id),
    CHECK ((resolution IS NULL) = (resolved_batch_id IS NULL))
) STRICT;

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

ALTER TABLE journal_entries ADD COLUMN refused_transaction_id INTEGER REFERENCES refused_transactions (id);

DROP TRIGGER journal_entries_name_one_record;

CREATE TRIGGER journal_entries_name_one_record
BEFORE INSERT ON journal_entries
WHEN (NEW.key_id IS NOT NULL)
    + (NEW.category_request_id IS NOT NULL)
    + (NEW.account_id IS NOT NULL)
    + (NEW.provider_connection_id IS NOT NULL)
    + (NEW.transaction_id IS NOT NULL)
    + (NEW.transaction_link_id IS NOT NULL)
    + (NEW.file_import_id IS NOT NULL)
    + (NEW.rule_id IS NOT NULL)
    + (NEW.category_id IS NOT NULL)
    + (NEW.refused_transaction_id IS NOT NULL) <> 1
BEGIN
    SELECT RAISE(ABORT, 'a journal entry names exactly one record');
END;
