-- Step 16: a provider link names its feed, the connection and the provider's identifier for one account, so an account row whose identifier changed on the same connection tells the reports of its two feeds apart (ADR-0023 decisions 5 and 18).
ALTER TABLE transaction_links ADD COLUMN provider_account TEXT;

-- A stored link's feed is the one its account row names, when that row still belongs to the link's connection.
UPDATE transaction_links
SET provider_account = (
    SELECT accounts.provider_account FROM transactions JOIN accounts ON accounts.id = transactions.account_id
    WHERE transactions.id = transaction_links.transaction_id
        AND accounts.provider_connection_id = transaction_links.provider_connection_id
)
WHERE provider_connection_id IS NOT NULL;

-- A row reopened onto a later connection names that connection's feed. The journal entries of the reopening hold the feed it had before.
UPDATE transaction_links
SET provider_account = (
    SELECT json_extract(feed.old_value, '$')
    FROM transactions
    JOIN journal_entries AS moved ON moved.account_id = transactions.account_id AND moved.field = 'provider_connection'
        AND json_extract(moved.old_value, '$') = transaction_links.provider_connection_id
    JOIN journal_entries AS feed ON feed.batch_id = moved.batch_id AND feed.account_id = moved.account_id
        AND feed.field = 'provider_account'
    WHERE transactions.id = transaction_links.transaction_id
    ORDER BY moved.id DESC
    LIMIT 1
)
WHERE provider_connection_id IS NOT NULL AND provider_account IS NULL;

-- One live link per feed on a transaction, so an ended feed of a connection and its live one can each link the same purchase.
DROP INDEX transaction_links_one_live_per_provider;

CREATE UNIQUE INDEX transaction_links_one_live_per_feed ON transaction_links (transaction_id, provider_connection_id, provider_account)
WHERE provider_connection_id IS NOT NULL AND removed_at IS NULL;

DROP TRIGGER transaction_links_name_one_source;

-- A file link joins a transaction of the import's account, and a file never removes what it supplied.
CREATE TRIGGER transaction_links_name_one_source
BEFORE INSERT ON transaction_links
WHEN (NEW.provider_connection_id IS NOT NULL) + (NEW.file_import_id IS NOT NULL) <> 1
    OR (NEW.provider_connection_id IS NOT NULL AND NEW.source_identifier IS NULL)
    OR (NEW.provider_connection_id IS NULL) IS NOT (NEW.provider_account IS NULL)
    OR (NEW.file_import_id IS NOT NULL AND (
        (NEW.source_identifier IS NULL) IS NOT (SELECT format = 'csv' FROM file_imports WHERE id = NEW.file_import_id)
        OR NEW.removed_at IS NOT NULL
        OR (SELECT account_id FROM transactions WHERE id = NEW.transaction_id)
            IS NOT (SELECT account_id FROM file_imports WHERE id = NEW.file_import_id)
    ))
BEGIN
    SELECT RAISE(ABORT, 'a link names exactly one source with its identifier, none for a CSV row, a provider link names its feed, and a file link joins a transaction of its account');
END;

-- A provider link always names a feed. The feed changes only when the provider sends the same identifier for the account's new feed.
CREATE TRIGGER transaction_links_name_their_feed
BEFORE UPDATE ON transaction_links
WHEN (NEW.provider_connection_id IS NULL) IS NOT (NEW.provider_account IS NULL)
BEGIN
    SELECT RAISE(ABORT, 'a provider link names its feed, and a file link has none');
END;

-- Stops the upgrade when a stored provider link has no feed: this changes no value, and the trigger above refuses such a link.
UPDATE transaction_links SET provider_account = provider_account
WHERE provider_connection_id IS NOT NULL AND provider_account IS NULL;
