-- Step 18: a provider link names its feed, the connection and the provider's identifier for one account, so an account row whose identifier changed on the same connection tells the reports of its two feeds apart (ADR-0023 decisions 5 and 18).
ALTER TABLE transaction_links ADD COLUMN provider_account TEXT;

-- A stored link's feed is the one its transaction's account had on the link's connection. Two later changes hide it, and the journal holds both. An account row reopened onto a later connection names that connection's feed, and the entries of the reopening hold the feed it had before. A purchase that a later connection moved to another account belongs to that account now, and its first move after the removal of the link's connection holds the account it belonged to before.
WITH feeds AS MATERIALIZED (
    SELECT id AS account_id, provider_connection_id, provider_account FROM accounts
    WHERE provider_connection_id IS NOT NULL
    UNION
    SELECT reopened.account_id, json_extract(reopened.old_value, '$'), json_extract(feed.old_value, '$')
    FROM journal_entries AS reopened
    CROSS JOIN journal_entries AS feed ON feed.batch_id = reopened.batch_id AND feed.account_id = reopened.account_id
        AND feed.field = 'provider_account'
    WHERE reopened.field = 'provider_connection'
), removals AS MATERIALIZED (
    SELECT provider_connection_id, id AS entry FROM journal_entries
    WHERE provider_connection_id IS NOT NULL AND field = 'removed_at'
), moved AS MATERIALIZED (
    SELECT links.id AS link_id, json_extract(moves.old_value, '$') AS account_id, min(moves.id)
    FROM journal_entries AS moves
    CROSS JOIN transaction_links AS links ON links.transaction_id = moves.transaction_id
    CROSS JOIN removals ON removals.provider_connection_id = links.provider_connection_id AND removals.entry < moves.id
    WHERE moves.transaction_id IS NOT NULL AND moves.field = 'account'
    GROUP BY links.id
)
UPDATE transaction_links
SET provider_account = feeds.provider_account
FROM transaction_links AS links
JOIN transactions ON transactions.id = links.transaction_id
LEFT JOIN moved ON moved.link_id = links.id
JOIN feeds ON feeds.account_id = coalesce(moved.account_id, transactions.account_id)
    AND feeds.provider_connection_id = links.provider_connection_id
WHERE links.id = transaction_links.id;

-- One live link per feed on a transaction, so an ended feed of a connection and its live one can each link the same purchase.
DROP INDEX transaction_links_one_live_per_provider;

CREATE UNIQUE INDEX transaction_links_one_live_per_feed ON transaction_links (transaction_id, provider_connection_id, provider_account)
WHERE provider_connection_id IS NOT NULL AND removed_at IS NULL;

-- An identifier is unique among the live links of its feed: the provider can send one identifier for an ended feed and for the live one.
DROP INDEX transaction_links_by_live_provider_identifier;

CREATE UNIQUE INDEX transaction_links_by_live_feed_identifier ON transaction_links (provider_connection_id, provider_account, source_identifier)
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

-- A provider link always names a feed, and never another one.
CREATE TRIGGER transaction_links_name_their_feed
BEFORE UPDATE ON transaction_links
WHEN (NEW.provider_connection_id IS NULL) IS NOT (NEW.provider_account IS NULL)
    OR NEW.provider_account IS NOT OLD.provider_account
BEGIN
    SELECT RAISE(ABORT, 'a provider link names its feed and keeps it, and a file link has none');
END;

-- Stops the upgrade when a stored provider link has no feed: this changes no value, and the trigger above refuses such a link.
UPDATE transaction_links SET provider_account = provider_account
WHERE provider_connection_id IS NOT NULL AND provider_account IS NULL;
