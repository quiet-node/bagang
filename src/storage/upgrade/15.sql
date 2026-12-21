-- Step 15: when each provider connection's own sync last failed (ADR-0013 decision 8, ADR-0023 decision 2).

-- `last_failed_at` is when the connection's last sync failed, set with `last_error` and cleared with it by a finished repair or a successful update. A failing connection is synced again 15 minutes after its own failure, never after another connection's. It is the engine's bookkeeping, like `last_error`. A connection stored before this step has none, so a failing one is synced at the next poll.
ALTER TABLE provider_connections ADD COLUMN last_failed_at INTEGER;
