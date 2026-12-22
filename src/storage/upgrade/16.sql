-- Step 16: connections to remove at Plaid, and which cancelled connects are settled (ADR-0013 decision 5).

-- The access token of a connection the engine will not keep, held from its exchange until Plaid removed the connection, so a stop does not lose the one token that can remove it, and the Plaid environment it was made in, as only keys of that environment can remove it. It is engine bookkeeping and is never journaled.
CREATE TABLE connections_to_remove (
    access_token TEXT PRIMARY KEY NOT NULL CHECK (access_token <> ''),
    environment TEXT NOT NULL CHECK (environment IN ('sandbox', 'production'))
) STRICT;

-- `settled` is 1 once Plaid needs to be asked nothing more about a cancelled connect: its connection was handed to `connections_to_remove`, its public token was refused, its time is past, or a restore cancelled it. A restore takes the value of a connect the replaced database held as cancelled from that database. One cancelled before this step is settled, as a restore may have cancelled it and its connection may then be one in use.
ALTER TABLE sign_in_sessions ADD COLUMN settled INTEGER NOT NULL DEFAULT 0 CHECK (settled IN (0, 1));
UPDATE sign_in_sessions SET settled = 1 WHERE state = 'cancelled';
