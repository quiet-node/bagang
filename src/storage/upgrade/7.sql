-- Step 7: sign-in sessions, and what a repair needs on a provider connection (ADR-0023 decisions 2 and 3, ADR-0013 decisions 5 and 6).

-- A sign-in session on Plaid's hosted page that waits for its result (decision 3). The server stores it and asks Plaid for the result, so a lost command does not strand a finished sign-in.
-- `kind` is connect or repair. A repair session names the connection it repairs from the start; a connect session names the connection it made once it finished. `link_token` and `url` are Plaid's, and `expires_at` is when the sign-in stops working: when its address or its link token expires, whichever is first.
-- `state`: waiting while the server asks Plaid for the result; answering once a connect session finished, while its access token and Plaid's identifier for the connection are held here until the owner answers whether each new account is a closed one; finished, cancelled or expired once ended. The access token is held only while answering, and is never written to the journal.
CREATE TABLE sign_in_sessions (
    id INTEGER PRIMARY KEY,
    kind TEXT NOT NULL CHECK (kind IN ('connect', 'repair')),
    provider_connection_id INTEGER REFERENCES provider_connections (id),
    link_token TEXT NOT NULL,
    url TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    expires_at INTEGER NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('waiting', 'answering', 'finished', 'cancelled', 'expired')),
    access_token TEXT,
    provider_item TEXT,
    ended_at INTEGER,
    CHECK (kind = 'connect' OR provider_connection_id IS NOT NULL),
    CHECK (kind = 'repair' OR state <> 'finished' OR provider_connection_id IS NOT NULL),
    CHECK (kind = 'connect' OR state <> 'answering'),
    CHECK ((state = 'answering') = (access_token IS NOT NULL)),
    CHECK ((access_token IS NULL) = (provider_item IS NULL)),
    CHECK ((state IN ('finished', 'cancelled', 'expired')) = (ended_at IS NOT NULL))
) STRICT;

-- One sign-in is open at a time: waiting or answering.
CREATE UNIQUE INDEX sign_in_sessions_one_open ON sign_in_sessions ((1))
WHERE state IN ('waiting', 'answering');

-- `repair_needed_at` is when the engine learned that the connection needs the owner to sign in again: from a fetch that returned ITEM_LOGIN_REQUIRED or ACCESS_NOT_GRANTED (ADR-0013 decision 6); the poll's state read after a sync does not set it. It is the engine's bookkeeping, like `last_error`, and is cleared by a finished repair or a successful update. `repaired_at` is the time of the last finished repair, journaled by its batch.
ALTER TABLE provider_connections ADD COLUMN repair_needed_at INTEGER;
ALTER TABLE provider_connections ADD COLUMN repaired_at INTEGER;
