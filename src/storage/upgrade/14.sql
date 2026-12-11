-- Step 14: category requests to rename or merge a category, or to change its kind (ADR-0023 decision 11, ADR-0009 decision 1).

-- A create names its new category's name and kind. A rename names the category and its new name. A merge names the category merged away and the category it is merged into, two different ones. A change of kind names the category and its new kind. SQLite cannot widen a table's checks in place, so the table of step 1 is rebuilt with every row and identifier kept; the journal names requests by identifier, and the upgrade runner's foreign key check confirms every reference before it commits.
CREATE TABLE category_requests_14 (
    id INTEGER PRIMARY KEY,
    change TEXT NOT NULL CHECK (change IN ('create', 'rename', 'merge', 'change_kind')),
    category_id INTEGER REFERENCES categories (id),
    into_category_id INTEGER REFERENCES categories (id),
    name TEXT CHECK (length(name) BETWEEN 1 AND 40),
    kind TEXT CHECK (kind IN ('spending', 'income', 'transfer')),
    key_id INTEGER NOT NULL REFERENCES keys (id),
    state TEXT NOT NULL CHECK (state IN ('waiting', 'approved', 'declined', 'lapsed')),
    created_batch_id INTEGER NOT NULL REFERENCES batches (id),
    answered_by TEXT CHECK (answered_by IN ('client', 'owner_command')),
    applied_batch_id INTEGER REFERENCES batches (id),
    CHECK ((state IN ('approved', 'declined')) = (answered_by IS NOT NULL)),
    CHECK (applied_batch_id IS NULL OR state = 'approved'),
    CHECK (CASE change
        WHEN 'create' THEN category_id IS NULL AND into_category_id IS NULL AND name IS NOT NULL AND kind IS NOT NULL
        WHEN 'rename' THEN category_id IS NOT NULL AND into_category_id IS NULL AND name IS NOT NULL AND kind IS NULL
        WHEN 'merge' THEN category_id IS NOT NULL AND into_category_id IS NOT NULL AND into_category_id <> category_id AND name IS NULL AND kind IS NULL
        WHEN 'change_kind' THEN category_id IS NOT NULL AND into_category_id IS NULL AND name IS NULL AND kind IS NOT NULL
    END)
) STRICT;

INSERT INTO category_requests_14 (id, change, name, kind, key_id, state, created_batch_id, answered_by, applied_batch_id)
SELECT id, change, name, kind, key_id, state, created_batch_id, answered_by, applied_batch_id FROM category_requests;

DROP TABLE category_requests;

ALTER TABLE category_requests_14 RENAME TO category_requests;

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
    OR NEW.category_id IS NOT OLD.category_id
    OR NEW.into_category_id IS NOT OLD.into_category_id
    OR NEW.name IS NOT OLD.name
    OR NEW.kind IS NOT OLD.kind
    OR NEW.key_id IS NOT OLD.key_id
    OR NEW.created_batch_id IS NOT OLD.created_batch_id
    OR OLD.state <> 'waiting'
BEGIN
    SELECT RAISE(ABORT, 'a category request keeps its facts, and only a waiting request is answered or lapses, once');
END;
