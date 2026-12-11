-- Step 8: the index of matching across sources (ADR-0023 decision 32, ADR-0006 decision 2): transactions by account, posted date, and amount.
CREATE INDEX transactions_by_match ON transactions (account_id, posted_date, amount);
