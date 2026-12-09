-- Step 5: file imports, the second kind of source (ADR-0023 decisions 2 and 5, ADR-0024 decisions 3, 9, 14 and 16).

-- A file import (decision 2): the account it names, the file's name and format, the time of the import, and whether it is excluded. An OFX or QFX file is read as OFX. Only `excluded` changes, both ways, because undoing an exclusion includes the import again.
CREATE TABLE file_imports (
    id INTEGER PRIMARY KEY,
    account_id INTEGER NOT NULL REFERENCES accounts (id),
    file_name TEXT NOT NULL,
    format TEXT NOT NULL CHECK (format IN ('ofx', 'csv')),
    imported_at INTEGER NOT NULL,
    excluded INTEGER NOT NULL DEFAULT 0 CHECK (excluded IN (0, 1))
) STRICT;

-- A closed account accepts no import (ADR-0024 decision 13).
CREATE TRIGGER file_imports_go_into_an_open_account
BEFORE INSERT ON file_imports
WHEN NOT EXISTS (SELECT 1 FROM accounts WHERE id = NEW.account_id AND closed = 0)
BEGIN
    SELECT RAISE(ABORT, 'a file is imported into an open account');
END;

CREATE TRIGGER file_imports_keep_their_facts
BEFORE UPDATE ON file_imports
WHEN NEW.id IS NOT OLD.id
    OR NEW.account_id IS NOT OLD.account_id
    OR NEW.file_name IS NOT OLD.file_name
    OR NEW.format IS NOT OLD.format
    OR NEW.imported_at IS NOT OLD.imported_at
BEGIN
    SELECT RAISE(ABORT, 'a file import keeps its facts, and only its exclusion changes');
END;

CREATE TRIGGER file_imports_are_never_deleted
BEFORE DELETE ON file_imports
BEGIN
    SELECT RAISE(ABORT, 'file imports are never deleted');
END;

-- A link from a file import. An OFX link holds the bank's identifier, `FITID`; a CSV row carries none (decision 5).
ALTER TABLE transaction_links ADD COLUMN file_import_id INTEGER REFERENCES file_imports (id);

-- A source identifier is unique within its source (decision 17), and a transaction has at most one link to each source (decision 18).
CREATE UNIQUE INDEX transaction_links_by_file_identifier ON transaction_links (file_import_id, source_identifier)
WHERE file_import_id IS NOT NULL AND source_identifier IS NOT NULL;

CREATE UNIQUE INDEX transaction_links_one_per_file_import ON transaction_links (transaction_id, file_import_id)
WHERE file_import_id IS NOT NULL;

DROP TRIGGER transaction_links_name_one_source;

-- A file link joins a transaction of the import's account, and a file never removes what it supplied.
CREATE TRIGGER transaction_links_name_one_source
BEFORE INSERT ON transaction_links
WHEN (NEW.provider_connection_id IS NOT NULL) + (NEW.file_import_id IS NOT NULL) <> 1
    OR (NEW.provider_connection_id IS NOT NULL AND NEW.source_identifier IS NULL)
    OR (NEW.file_import_id IS NOT NULL AND (
        (NEW.source_identifier IS NULL) IS NOT (SELECT format = 'csv' FROM file_imports WHERE id = NEW.file_import_id)
        OR NEW.removed_at IS NOT NULL
        OR (SELECT account_id FROM transactions WHERE id = NEW.transaction_id)
            IS NOT (SELECT account_id FROM file_imports WHERE id = NEW.file_import_id)
    ))
BEGIN
    SELECT RAISE(ABORT, 'a link names exactly one source with its identifier, none for a CSV row, and a file link joins a transaction of its account');
END;

DROP TRIGGER transaction_links_keep_their_facts;

CREATE TRIGGER transaction_links_keep_their_facts
BEFORE UPDATE ON transaction_links
WHEN NEW.id IS NOT OLD.id
    OR NEW.transaction_id IS NOT OLD.transaction_id
    OR NEW.provider_connection_id IS NOT OLD.provider_connection_id
    OR NEW.file_import_id IS NOT OLD.file_import_id
    OR NEW.source_identifier IS NOT OLD.source_identifier
    OR (NEW.file_import_id IS NOT NULL AND NEW.removed_at IS NOT NULL)
BEGIN
    SELECT RAISE(ABORT, 'a link keeps the transaction, the source and the identifier it joins');
END;

-- The one predicate of what is counted (decision 29): posted, not marked as a duplicate, and with at least one live link. A link is live when its source has not removed the transaction and its source is not an excluded import (decision 5).
DROP VIEW counted_transactions;

CREATE VIEW counted_transactions AS
SELECT transactions.*
FROM transactions
WHERE state = 'posted'
    AND duplicate_of_id IS NULL
    AND EXISTS (
        SELECT 1 FROM transaction_links
        LEFT JOIN file_imports ON file_imports.id = transaction_links.file_import_id
        WHERE transaction_links.transaction_id = transactions.id
            AND transaction_links.removed_at IS NULL
            AND file_imports.excluded IS NOT 1
    );

-- The journal names a file import.
ALTER TABLE journal_entries ADD COLUMN file_import_id INTEGER REFERENCES file_imports (id);

DROP TRIGGER journal_entries_name_one_record;

CREATE TRIGGER journal_entries_name_one_record
BEFORE INSERT ON journal_entries
WHEN (NEW.key_id IS NOT NULL)
    + (NEW.category_request_id IS NOT NULL)
    + (NEW.account_id IS NOT NULL)
    + (NEW.provider_connection_id IS NOT NULL)
    + (NEW.transaction_id IS NOT NULL)
    + (NEW.transaction_link_id IS NOT NULL)
    + (NEW.file_import_id IS NOT NULL) <> 1
BEGIN
    SELECT RAISE(ABORT, 'a journal entry names exactly one record');
END;
