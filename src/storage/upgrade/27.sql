-- Step 27: when the bank's account list last named each account of a provider connection (ADR-0013 decision 8, issue #328).

ALTER TABLE accounts ADD COLUMN last_listed_at INTEGER;
