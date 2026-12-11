-- Step 12: a provider link is unique among the links that have not ended (ADR-0023 decisions 17 and 18, amended 2026-12-11), so a connection can link a transaction again after it removed it, and can link an identifier it sent again to another transaction. Links stay looked up by source and identifier, whatever their state, and are indexed by their transaction for matching and the counted set (decision 32).
DROP INDEX transaction_links_by_provider_identifier;
DROP INDEX transaction_links_one_per_provider;

CREATE UNIQUE INDEX transaction_links_by_live_provider_identifier ON transaction_links (provider_connection_id, source_identifier)
WHERE provider_connection_id IS NOT NULL AND removed_at IS NULL;

CREATE UNIQUE INDEX transaction_links_one_live_per_provider ON transaction_links (transaction_id, provider_connection_id)
WHERE provider_connection_id IS NOT NULL AND removed_at IS NULL;

CREATE INDEX transaction_links_by_provider_identifier ON transaction_links (provider_connection_id, source_identifier)
WHERE provider_connection_id IS NOT NULL;

CREATE INDEX transaction_links_by_transaction ON transaction_links (transaction_id);
