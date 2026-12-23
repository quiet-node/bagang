-- Step 19: the bank of each provider connection, and why a finished connect was refused (ADR-0013 decision 5, ADR-0023 decision 2).

-- `provider_institution` is Plaid's identifier for the bank, or null while Plaid has named none, as for a connection stored before this step. It is a fact of the connection, as `provider_item` is, set once and then kept. One environment holds at most one live connection per institution identifier; a connection without one is outside this rule.
ALTER TABLE provider_connections ADD COLUMN provider_institution TEXT CHECK (provider_institution <> '');
CREATE UNIQUE INDEX provider_connections_one_live_per_institution ON provider_connections (environment, provider_institution)
    WHERE provider_institution IS NOT NULL AND removed_at IS NULL;

DROP TRIGGER provider_connections_keep_their_facts;
CREATE TRIGGER provider_connections_keep_their_facts
BEFORE UPDATE ON provider_connections
WHEN NEW.id IS NOT OLD.id
    OR NEW.environment IS NOT OLD.environment
    OR NEW.provider_item IS NOT OLD.provider_item
    OR (OLD.provider_institution IS NOT NULL AND NEW.provider_institution IS NOT OLD.provider_institution)
    OR NEW.created_batch_id IS NOT OLD.created_batch_id
    OR (OLD.removed_at IS NOT NULL AND NEW.removed_at IS NOT OLD.removed_at)
BEGIN
    SELECT RAISE(ABORT, 'a provider connection keeps its facts, and records its removal once');
END;

-- `provider_institution` is the bank a connect finished at, kept from before its exchange until its connection is stored. `refused_for` is the live connection at that bank when the connect was refused: it ended as expired, and no connection of it was stored. Its public token was not exchanged, or, when the bank turned out connected only after the exchange, the connection it made is in `connections_to_remove` until it is removed at Plaid.
ALTER TABLE sign_in_sessions ADD COLUMN provider_institution TEXT CHECK (provider_institution <> '');
ALTER TABLE sign_in_sessions ADD COLUMN refused_for INTEGER REFERENCES provider_connections (id)
    CHECK (refused_for IS NULL OR (kind = 'connect' AND state = 'expired'));
