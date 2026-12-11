-- Step 10: the journal names categories, so the batch that applies an approved category request journals the category it creates (ADR-0009 decision 5).

ALTER TABLE journal_entries ADD COLUMN category_id INTEGER REFERENCES categories (id);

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
    + (NEW.category_id IS NOT NULL) <> 1
BEGIN
    SELECT RAISE(ABORT, 'a journal entry names exactly one record');
END;
