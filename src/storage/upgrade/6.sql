-- Step 6: rules (ADR-0023 decision 7, ADR-0004), what set a transaction's category, and the work queue (ADR-0023 decision 29).

-- A rule holds merchant text and a category. `text` is the merchant text with control and invisible characters removed (ADR-0008 decision 2); `folded_text` is its matching form, folded by the engine: repeated spaces as one, upper and lower case folded beyond ASCII. The matching form is at least 3 characters (ADR-0004 decision 3).
-- A rule leaves force only when the batch that created it is undone; `undone_by_batch_id` is that undo, and the rule is kept (ADR-0004 decision 5). Two rules in force never hold the same folded text.
CREATE TABLE rules (
    id INTEGER PRIMARY KEY,
    text TEXT NOT NULL,
    folded_text TEXT NOT NULL CHECK (length(folded_text) >= 3),
    category_id INTEGER NOT NULL REFERENCES categories (id),
    created_batch_id INTEGER NOT NULL REFERENCES batches (id),
    undone_by_batch_id INTEGER REFERENCES batches (id)
) STRICT;

CREATE UNIQUE INDEX rules_in_force_by_text ON rules (folded_text)
WHERE undone_by_batch_id IS NULL;

CREATE TRIGGER rules_are_never_deleted
BEFORE DELETE ON rules
BEGIN
    SELECT RAISE(ABORT, 'rules are never deleted');
END;

-- A rule keeps its text and the batch that made it. A correction changes its category, and its undo is recorded once.
CREATE TRIGGER rules_keep_their_facts
BEFORE UPDATE ON rules
WHEN NEW.id IS NOT OLD.id
    OR NEW.text IS NOT OLD.text
    OR NEW.folded_text IS NOT OLD.folded_text
    OR NEW.created_batch_id IS NOT OLD.created_batch_id
    OR (OLD.undone_by_batch_id IS NOT NULL AND NEW.undone_by_batch_id IS NOT OLD.undone_by_batch_id)
BEGIN
    SELECT RAISE(ABORT, 'a rule keeps its text and its batch, and records its undo once');
END;

-- What set a transaction's category: the batch of a direct change, or a rule (ADR-0004 decision 6). Exactly one, when it has a category.
ALTER TABLE transactions ADD COLUMN category_set_by_rule_id INTEGER REFERENCES rules (id);

DROP TRIGGER transactions_name_what_set_the_category;
DROP TRIGGER transactions_keep_naming_what_set_the_category;

CREATE TRIGGER transactions_name_what_set_the_category
BEFORE INSERT ON transactions
WHEN (NEW.category_id IS NOT NULL) + (NEW.category_set_by_batch_id IS NOT NULL) + (NEW.category_set_by_rule_id IS NOT NULL) NOT IN (0, 2)
    OR (NEW.category_set_by_batch_id IS NOT NULL AND NEW.category_set_by_rule_id IS NOT NULL)
BEGIN
    SELECT RAISE(ABORT, 'a transaction with a category names what set it: a batch or a rule');
END;

CREATE TRIGGER transactions_keep_naming_what_set_the_category
BEFORE UPDATE ON transactions
WHEN (NEW.category_id IS NOT NULL) + (NEW.category_set_by_batch_id IS NOT NULL) + (NEW.category_set_by_rule_id IS NOT NULL) NOT IN (0, 2)
    OR (NEW.category_set_by_batch_id IS NOT NULL AND NEW.category_set_by_rule_id IS NOT NULL)
BEGIN
    SELECT RAISE(ABORT, 'a transaction with a category names what set it: a batch or a rule');
END;

-- Indexes (ADR-0023 decision 32): transactions by the rule that set their category, and the work queue in date order.
CREATE INDEX transactions_by_rule ON transactions (category_set_by_rule_id)
WHERE category_set_by_rule_id IS NOT NULL;

CREATE INDEX transactions_in_queue ON transactions (posted_date, id)
WHERE category_id IS NULL;

-- The one definition of a live link (ADR-0023 decision 5): its source has not removed the transaction, and its source is not an excluded import. Both the counted set and the work queue read it.
CREATE VIEW live_transaction_links AS
SELECT transaction_links.*
FROM transaction_links
LEFT JOIN file_imports ON file_imports.id = transaction_links.file_import_id
WHERE transaction_links.removed_at IS NULL
    AND file_imports.excluded IS NOT 1;

DROP VIEW counted_transactions;

CREATE VIEW counted_transactions AS
SELECT transactions.*
FROM transactions
WHERE state = 'posted'
    AND duplicate_of_id IS NULL
    AND EXISTS (
        SELECT 1 FROM live_transaction_links
        WHERE live_transaction_links.transaction_id = transactions.id
    );

-- The work queue (ADR-0023 decision 29): no category, not marked as a duplicate, and at least one live link, pending or posted.
CREATE VIEW work_queue AS
SELECT transactions.*
FROM transactions
WHERE category_id IS NULL
    AND duplicate_of_id IS NULL
    AND EXISTS (
        SELECT 1 FROM live_transaction_links
        WHERE live_transaction_links.transaction_id = transactions.id
    );

-- The journal names rules.
ALTER TABLE journal_entries ADD COLUMN rule_id INTEGER REFERENCES rules (id);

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
    + (NEW.rule_id IS NOT NULL) <> 1
BEGIN
    SELECT RAISE(ABORT, 'a journal entry names exactly one record');
END;
