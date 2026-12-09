-- Step 4: provider connections, transactions, and the links between a transaction and its sources (ADR-0023 decisions 2, 4 and 5).
-- Rules that a later step must widen, such as a second kind of source (#37, #38) or a rule that set a category (#17), are triggers or partial indexes, which a later step replaces without rebuilding a table.

-- A provider connection (decision 2). `provider_item` is Plaid's identifier for the connection. The access token is stored as received (ADR-0007 decisions 4 and 5) and is never written to the journal. `cursor` is the bookmark for transaction changes, empty before the first fetch. `history_complete` is set once Plaid reports `HISTORICAL_UPDATE_COMPLETE` (ADR-0013 decision 9). `last_error` holds the current error of the connection, in words that name no secret.
CREATE TABLE provider_connections (
    id INTEGER PRIMARY KEY,
    environment TEXT NOT NULL CHECK (environment IN ('sandbox', 'production')),
    provider_item TEXT NOT NULL UNIQUE,
    access_token TEXT NOT NULL,
    cursor TEXT NOT NULL DEFAULT '',
    history_complete INTEGER NOT NULL DEFAULT 0 CHECK (history_complete IN (0, 1)),
    last_ok_at INTEGER,
    last_error TEXT,
    created_batch_id INTEGER NOT NULL REFERENCES batches (id),
    removed_at INTEGER
) STRICT;

CREATE TRIGGER provider_connections_are_never_deleted
BEFORE DELETE ON provider_connections
BEGIN
    SELECT RAISE(ABORT, 'provider connections are never deleted');
END;

-- A connection keeps who it is. Its removal is recorded once.
CREATE TRIGGER provider_connections_keep_their_facts
BEFORE UPDATE ON provider_connections
WHEN NEW.id IS NOT OLD.id
    OR NEW.environment IS NOT OLD.environment
    OR NEW.provider_item IS NOT OLD.provider_item
    OR NEW.created_batch_id IS NOT OLD.created_batch_id
    OR (OLD.removed_at IS NOT NULL AND NEW.removed_at IS NOT OLD.removed_at)
BEGIN
    SELECT RAISE(ABORT, 'a provider connection keeps its facts, and records its removal once');
END;

-- An account from a provider names its connection and the provider's identifier for the account (decision 1). An account an owner command created has neither.
ALTER TABLE accounts ADD COLUMN provider_connection_id INTEGER REFERENCES provider_connections (id);
ALTER TABLE accounts ADD COLUMN provider_account TEXT
    CHECK ((provider_connection_id IS NULL) = (provider_account IS NULL));

CREATE UNIQUE INDEX accounts_by_provider_account ON accounts (provider_connection_id, provider_account)
WHERE provider_connection_id IS NOT NULL;

-- A transaction (decision 4), held once however many sources supplied it. Its bank facts are the account, the amount, the posted date, the authorized date and the description as received; only the provider changes them. The amount is an i64 count of cents, positive when money left the account (decision 22). A date is TEXT YYYY-MM-DD (decision 30).
-- `replaced_pending_id` is the pending transaction this posted one replaced (decision 28). `category_set_by_batch_id` is the batch of the direct change that set the category; #17 adds the rule that set it.
CREATE TABLE transactions (
    id INTEGER PRIMARY KEY,
    account_id INTEGER NOT NULL REFERENCES accounts (id),
    amount INTEGER NOT NULL,
    posted_date TEXT NOT NULL CHECK (posted_date GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]'),
    authorized_date TEXT CHECK (authorized_date GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]'),
    description TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('pending', 'posted')),
    duplicate_of_id INTEGER REFERENCES transactions (id),
    replaced_pending_id INTEGER REFERENCES transactions (id),
    category_id INTEGER REFERENCES categories (id),
    category_set_by_batch_id INTEGER REFERENCES batches (id),
    CHECK (duplicate_of_id IS NOT id),
    CHECK (replaced_pending_id IS NOT id)
) STRICT;

-- A pending transaction is replaced by one posted transaction at most.
CREATE UNIQUE INDEX transactions_by_replaced_pending ON transactions (replaced_pending_id)
WHERE replaced_pending_id IS NOT NULL;

-- A category is set by exactly one thing. #17 replaces these triggers when it adds the rule.
CREATE TRIGGER transactions_name_what_set_the_category
BEFORE INSERT ON transactions
WHEN (NEW.category_id IS NULL) <> (NEW.category_set_by_batch_id IS NULL)
BEGIN
    SELECT RAISE(ABORT, 'a transaction with a category names what set it');
END;

CREATE TRIGGER transactions_keep_naming_what_set_the_category
BEFORE UPDATE ON transactions
WHEN (NEW.category_id IS NULL) <> (NEW.category_set_by_batch_id IS NULL)
BEGIN
    SELECT RAISE(ABORT, 'a transaction with a category names what set it');
END;

CREATE TRIGGER transactions_are_never_deleted
BEFORE DELETE ON transactions
BEGIN
    SELECT RAISE(ABORT, 'transactions are never deleted');
END;

-- A link (decision 5): one source supplied one transaction, with that source's own identifier for it. Each kind of source has its own column, a foreign key; exactly one is set. `removed_at` is when the source removed the transaction. Links are kept.
CREATE TABLE transaction_links (
    id INTEGER PRIMARY KEY,
    transaction_id INTEGER NOT NULL REFERENCES transactions (id),
    provider_connection_id INTEGER REFERENCES provider_connections (id),
    source_identifier TEXT,
    removed_at INTEGER
) STRICT;

-- A source identifier is unique within its source (decision 17), and a transaction has at most one link to each source (decision 18).
CREATE UNIQUE INDEX transaction_links_by_provider_identifier ON transaction_links (provider_connection_id, source_identifier)
WHERE provider_connection_id IS NOT NULL;

CREATE UNIQUE INDEX transaction_links_one_per_provider ON transaction_links (transaction_id, provider_connection_id)
WHERE provider_connection_id IS NOT NULL;

-- A trigger, not a CHECK, so that #37 and #38 add the column of a file import and replace it.
CREATE TRIGGER transaction_links_name_one_source
BEFORE INSERT ON transaction_links
WHEN (NEW.provider_connection_id IS NOT NULL) <> 1
    OR (NEW.provider_connection_id IS NOT NULL AND NEW.source_identifier IS NULL)
BEGIN
    SELECT RAISE(ABORT, 'a link names exactly one source, and a provider link its identifier');
END;

-- A link keeps what it joins. Only its removal changes, and a source that reports the transaction again clears it.
CREATE TRIGGER transaction_links_keep_their_facts
BEFORE UPDATE ON transaction_links
WHEN NEW.id IS NOT OLD.id
    OR NEW.transaction_id IS NOT OLD.transaction_id
    OR NEW.provider_connection_id IS NOT OLD.provider_connection_id
    OR NEW.source_identifier IS NOT OLD.source_identifier
BEGIN
    SELECT RAISE(ABORT, 'a link keeps the transaction, the source and the identifier it joins');
END;

CREATE TRIGGER transaction_links_are_never_deleted
BEFORE DELETE ON transaction_links
BEGIN
    SELECT RAISE(ABORT, 'links are never deleted');
END;

-- The one predicate of what is counted (decision 29): posted, not marked as a duplicate, and with at least one live link. A link is live when its source has not removed the transaction; #38 adds the excluded import. Every total reads this view.
CREATE VIEW counted_transactions AS
SELECT transactions.*
FROM transactions
WHERE state = 'posted'
    AND duplicate_of_id IS NULL
    AND EXISTS (
        SELECT 1 FROM transaction_links
        WHERE transaction_links.transaction_id = transactions.id
            AND transaction_links.removed_at IS NULL
    );

-- The journal names the new kinds of record.
ALTER TABLE journal_entries ADD COLUMN provider_connection_id INTEGER REFERENCES provider_connections (id);
ALTER TABLE journal_entries ADD COLUMN transaction_id INTEGER REFERENCES transactions (id);
ALTER TABLE journal_entries ADD COLUMN transaction_link_id INTEGER REFERENCES transaction_links (id);

DROP TRIGGER journal_entries_name_one_record;

CREATE TRIGGER journal_entries_name_one_record
BEFORE INSERT ON journal_entries
WHEN (NEW.key_id IS NOT NULL)
    + (NEW.category_request_id IS NOT NULL)
    + (NEW.account_id IS NOT NULL)
    + (NEW.provider_connection_id IS NOT NULL)
    + (NEW.transaction_id IS NOT NULL)
    + (NEW.transaction_link_id IS NOT NULL) <> 1
BEGIN
    SELECT RAISE(ABORT, 'a journal entry names exactly one record');
END;
