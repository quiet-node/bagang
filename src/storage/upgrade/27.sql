-- Step 27: since when the account lists that the bank sent leave out an account of a provider connection, and when the bank sent the newest list that is stored (ADR-0013 decision 8, issue #328). Both are the engine's bookkeeping, so the journal holds no entry.

-- Empty while the newest list names the account, and until the first list after the upgrade.
ALTER TABLE accounts ADD COLUMN unlisted_since INTEGER;

ALTER TABLE provider_connections ADD COLUMN list_answered_at INTEGER;
