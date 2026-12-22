-- Step 16: when a connection's consent ends (ADR-0013 decision 6, issue #271).

-- `consent_expires_at` is the time Plaid reports in `consent_expiration_time`, in milliseconds since the Unix epoch. It is empty for a bank whose consent does not expire, and the state read after each sync overwrites it.
ALTER TABLE provider_connections ADD COLUMN consent_expires_at INTEGER;
