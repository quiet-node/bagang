-- Step 23: when Plaid last reached a connection's bank (ADR-0013 decision 6, issue #420).

-- `provider_reached_at` is the time Plaid reports in `status.transactions.last_successful_update`, in milliseconds since the Unix epoch. It is empty until a state read reports one. A state read that reports no time, or one that cannot be read, keeps the stored one.
ALTER TABLE provider_connections ADD COLUMN provider_reached_at INTEGER;
