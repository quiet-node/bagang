-- Step 17: connections to remove at Plaid, and which cancelled connects are settled (ADR-0013 decision 5).

-- The access token of a connection the engine will not keep, held from its exchange until Plaid removed the connection, so a stop does not lose the one token that can remove it, and the Plaid environment it was made in, as only keys of that environment can remove it. It is engine bookkeeping and is never journaled.
CREATE TABLE connections_to_remove (
    access_token TEXT PRIMARY KEY NOT NULL CHECK (access_token <> ''),
    environment TEXT NOT NULL CHECK (environment IN ('sandbox', 'production'))
) STRICT;

-- `settled` is 0 while Plaid may still have to be asked about a cancelled connect. It is 1 once the engine knows what became of it: its connection was handed to `connections_to_remove`, its public token was refused, or its time is past. It is 2 when a restore cancelled it and set it aside: Plaid is not asked, as its connection may be one in use, and the engine does not know what became of it. A restore takes a 0 or a 1 of the replaced database over that of the backup, never a 2. One cancelled before this step is set aside, as a restore may have cancelled it.
ALTER TABLE sign_in_sessions ADD COLUMN settled INTEGER NOT NULL DEFAULT 0 CHECK (settled IN (0, 1, 2));
UPDATE sign_in_sessions SET settled = 2 WHERE state = 'cancelled';
