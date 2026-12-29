-- Step 25: the name Plaid gives a connection's bank (ADR-0013 decision 6, issue #542).

-- `bank_name` is the name as Plaid last reported it for this connection, stored when the bank is connected and after each sync. It is empty on a connection stored before this step until its next sync. An answer without a name that can be read keeps the stored one.
ALTER TABLE provider_connections ADD COLUMN bank_name TEXT;
