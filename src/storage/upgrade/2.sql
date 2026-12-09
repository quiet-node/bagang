-- Step 2: accounts (ADR-0023 decision 1), the schema change of v0.0.2. An owner command creates an account with no provider, for file import (ADR-0024 decision 12).
-- The provider connection and the provider's identifier for the account arrive with the provider_connections table, in a later step that adds them as nullable columns with ALTER TABLE, so this table is never rebuilt.
-- An account is never deleted: a closed account keeps its history (decision 1). The institution and the last four digits are kept as the provider reports them; Plaid reports 2 to 4 characters, not always digits.

CREATE TABLE accounts (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL,
    institution TEXT,
    last_four TEXT,
    closed INTEGER NOT NULL DEFAULT 0 CHECK (closed IN (0, 1))
) STRICT;

CREATE TRIGGER accounts_are_never_deleted
BEFORE DELETE ON accounts
BEGIN
    SELECT RAISE(ABORT, 'accounts are never deleted');
END;

-- Creating and closing an account are journaled (ADR-0024 decision 13), so a journal entry may name an account.
ALTER TABLE journal_entries ADD COLUMN account_id INTEGER REFERENCES accounts (id);

DROP TRIGGER journal_entries_name_one_record;

CREATE TRIGGER journal_entries_name_one_record
BEFORE INSERT ON journal_entries
WHEN (NEW.key_id IS NOT NULL) + (NEW.category_request_id IS NOT NULL) + (NEW.account_id IS NOT NULL) <> 1
BEGIN
    SELECT RAISE(ABORT, 'a journal entry names exactly one record');
END;
