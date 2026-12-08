-- Step 1: the first schema, the tables of ADR-0023 decisions 8 to 11. It may change until v0.0.1 is tagged; after the tag, every change is a new step.
-- A time is INTEGER milliseconds since the Unix epoch, in UTC (decision 30). Nothing is ever deleted, and no reference cascades (decision 16).

CREATE TABLE keys (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL UNIQUE,
    kind TEXT NOT NULL CHECK (kind IN ('read_only', 'sorter', 'full')),
    hash BLOB NOT NULL UNIQUE CHECK (length(hash) = 32),
    created_batch_id INTEGER NOT NULL REFERENCES batches (id),
    removed_at INTEGER
) STRICT;

-- AUTOINCREMENT keeps the highest identifier ever given in sqlite_sequence, so a batch identifier is never given twice (ADR-0003 decision 4).
CREATE TABLE batches (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    created_at INTEGER NOT NULL,
    actor TEXT NOT NULL CHECK (actor IN ('agent', 'owner', 'engine')),
    agent_key_id INTEGER REFERENCES keys (id),
    operation TEXT NOT NULL,
    undone_by_batch_id INTEGER UNIQUE REFERENCES batches (id),
    CHECK ((actor = 'agent') = (agent_key_id IS NOT NULL))
) STRICT;

-- An entry names the record it changed with one column per kind of record, each a foreign key; exactly one is set. A NULL field means the entry holds the whole new record in new_value. A value is JSON text, and NULL is no value.
CREATE TABLE journal_entries (
    id INTEGER PRIMARY KEY,
    batch_id INTEGER NOT NULL REFERENCES batches (id),
    key_id INTEGER REFERENCES keys (id),
    category_request_id INTEGER REFERENCES category_requests (id),
    field TEXT,
    old_value TEXT CHECK (old_value IS NULL OR json_valid(old_value)),
    new_value TEXT CHECK (new_value IS NULL OR json_valid(new_value))
) STRICT;

CREATE INDEX journal_entries_by_batch ON journal_entries (batch_id);

-- A trigger, not a CHECK, so that a later step adds the column of a new kind of record and replaces this trigger without rebuilding the table.
CREATE TRIGGER journal_entries_name_one_record
BEFORE INSERT ON journal_entries
WHEN (NEW.key_id IS NOT NULL) + (NEW.category_request_id IS NOT NULL) <> 1
BEGIN
    SELECT RAISE(ABORT, 'a journal entry names exactly one record');
END;

CREATE TRIGGER journal_entries_are_never_updated
BEFORE UPDATE ON journal_entries
BEGIN
    SELECT RAISE(ABORT, 'journal entries are never updated');
END;

CREATE TRIGGER journal_entries_are_never_deleted
BEFORE DELETE ON journal_entries
BEGIN
    SELECT RAISE(ABORT, 'journal entries are never deleted');
END;

CREATE TRIGGER batches_are_never_deleted
BEFORE DELETE ON batches
BEGIN
    SELECT RAISE(ABORT, 'batches are never deleted');
END;

-- A batch keeps its facts. Only the batch that undid it is recorded later, once.
CREATE TRIGGER batches_keep_their_facts
BEFORE UPDATE ON batches
WHEN NEW.id IS NOT OLD.id
    OR NEW.created_at IS NOT OLD.created_at
    OR NEW.actor IS NOT OLD.actor
    OR NEW.agent_key_id IS NOT OLD.agent_key_id
    OR NEW.operation IS NOT OLD.operation
    OR (OLD.undone_by_batch_id IS NOT NULL AND NEW.undone_by_batch_id IS NOT OLD.undone_by_batch_id)
    OR NEW.undone_by_batch_id IS OLD.id
BEGIN
    SELECT RAISE(ABORT, 'a batch keeps its facts, and records the batch that undid it once');
END;

-- A removed key keeps its row, so its name is never taken again (decision 20).
CREATE TRIGGER keys_are_never_deleted
BEFORE DELETE ON keys
BEGIN
    SELECT RAISE(ABORT, 'keys are never deleted');
END;

CREATE TRIGGER keys_change_only_by_their_removal
BEFORE UPDATE ON keys
WHEN NEW.id IS NOT OLD.id
    OR NEW.name IS NOT OLD.name
    OR NEW.kind IS NOT OLD.kind
    OR NEW.hash IS NOT OLD.hash
    OR NEW.created_batch_id IS NOT OLD.created_batch_id
    OR OLD.removed_at IS NOT NULL
    OR NEW.removed_at IS NULL
BEGIN
    SELECT RAISE(ABORT, 'a key changes only when it is removed, once');
END;

-- Scheduled jobs (decision 12): one row for each job, written by the scheduler only. A run is the engine's own bookkeeping, not a change to the owner's records, so it writes no batch. The last failure is kept after a later success, so status can report it.
CREATE TABLE scheduled_jobs (
    name TEXT PRIMARY KEY,
    last_run_at INTEGER NOT NULL,
    last_result TEXT NOT NULL CHECK (last_result IN ('ok', 'failed')),
    last_ok_at INTEGER,
    last_failure_at INTEGER,
    last_failure TEXT,
    next_try_at INTEGER NOT NULL,
    CHECK ((last_failure_at IS NULL) = (last_failure IS NULL))
) STRICT;
-- A category request (ADR-0023 decision 11, ADR-0009). Its time is the time of the batch that made it. A create request names the category and its kind; the other changes arrive with their own columns in #18.
CREATE TABLE category_requests (
    id INTEGER PRIMARY KEY,
    change TEXT NOT NULL CHECK (change IN ('create')),
    name TEXT NOT NULL CHECK (length(name) BETWEEN 1 AND 40),
    kind TEXT NOT NULL CHECK (kind IN ('spending', 'income', 'transfer')),
    key_id INTEGER NOT NULL REFERENCES keys (id),
    state TEXT NOT NULL CHECK (state IN ('waiting', 'approved', 'declined', 'lapsed')),
    created_batch_id INTEGER NOT NULL REFERENCES batches (id),
    answered_by TEXT CHECK (answered_by IN ('client', 'owner_command')),
    applied_batch_id INTEGER REFERENCES batches (id),
    CHECK ((state IN ('approved', 'declined')) = (answered_by IS NOT NULL)),
    CHECK (applied_batch_id IS NULL OR state = 'approved')
) STRICT;

CREATE TRIGGER category_requests_are_never_deleted
BEFORE DELETE ON category_requests
BEGIN
    SELECT RAISE(ABORT, 'category requests are never deleted');
END;

-- A request keeps what was asked, by whom, and when. Only a waiting request is answered or lapses, once.
CREATE TRIGGER category_requests_keep_their_facts
BEFORE UPDATE ON category_requests
WHEN NEW.id IS NOT OLD.id
    OR NEW.change IS NOT OLD.change
    OR NEW.name IS NOT OLD.name
    OR NEW.kind IS NOT OLD.kind
    OR NEW.key_id IS NOT OLD.key_id
    OR NEW.created_batch_id IS NOT OLD.created_batch_id
    OR OLD.state <> 'waiting'
BEGIN
    SELECT RAISE(ABORT, 'a category request keeps its facts, and only a waiting request is answered or lapses, once');
END;
