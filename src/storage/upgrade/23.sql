-- Step 23: a provider link that a withdrawal ended names the withdrawn link, so that a purchase the bank sends again brings back every report that ended with it (ADR-0006 decision 14, issue #477).

-- `ended_by_link_id` is the link that the bank withdrew, on each link its withdrawal ended, that link included. It is empty on a live link, on a link that ended in another way, and on every link that ended before this step.
ALTER TABLE transaction_links ADD COLUMN ended_by_link_id INTEGER REFERENCES transaction_links (id)
    CHECK (ended_by_link_id IS NULL OR removed_at IS NOT NULL);

CREATE INDEX transaction_links_by_ending_link ON transaction_links (ended_by_link_id)
    WHERE ended_by_link_id IS NOT NULL;
