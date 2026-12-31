-- Step 16: when each provider connection's own sync last failed (ADR-0013 decision 8, ADR-0023 decision 2).

-- `last_failed_at` is when the connection's last sync failed, or succeeded and was followed by a state read that asks for a repair, set with `last_error` and cleared with it by a finished repair or a successful update. A failing connection is synced again 15 minutes after its own failure, or 4 hours after it while it needs a repair, never after another connection's. It is the engine's bookkeeping, like `last_error`. A connection stored before this step has none, so a failing one is synced at the next poll.
ALTER TABLE provider_connections ADD COLUMN last_failed_at INTEGER;
