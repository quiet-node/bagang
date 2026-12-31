-- Step 27: when the bank's account list last named each account of a provider connection, and when the engine last tried to read the list (ADR-0013 decision 8, issue #328).

ALTER TABLE accounts ADD COLUMN last_listed_at INTEGER;

-- Empty until the first poll after the upgrade tries the list; no account is judged before it.
ALTER TABLE provider_connections ADD COLUMN list_tried_at INTEGER;

-- An account of a connection starts at the connection's last successful sync, so the upgrade alone gives no warning. Before the first one it starts now; a step is SQL only, so it reads the clock here (ADR-0023 decision 30). It is the engine's bookkeeping, so the journal holds no entry.
UPDATE accounts
SET last_listed_at = coalesce(
    (SELECT last_ok_at FROM provider_connections WHERE provider_connections.id = accounts.provider_connection_id),
    unixepoch() * 1000
)
WHERE provider_connection_id IS NOT NULL;
