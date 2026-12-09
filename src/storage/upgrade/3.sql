-- Step 3: categories (ADR-0023 decisions 6 and 19, ADR-0004 decision 8), with the starter set.
-- A name is at most 40 characters on one line (ADR-0008 decision 9); the engine cleans it before it is stored. folded_name is the name with upper and lower case folded by the engine, beyond ASCII, so the unique folded name makes names unique ignoring case.
-- A category merged into another is kept, marked with the category it was merged into, and no longer offered.

CREATE TABLE categories (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL CHECK (length(name) BETWEEN 1 AND 40),
    folded_name TEXT NOT NULL UNIQUE,
    kind TEXT NOT NULL CHECK (kind IN ('spending', 'income', 'transfer')),
    merged_into_category_id INTEGER REFERENCES categories (id)
) STRICT;

CREATE TRIGGER categories_are_never_deleted
BEFORE DELETE ON categories
BEGIN
    SELECT RAISE(ABORT, 'categories are never deleted');
END;

-- The starter set covers all three kinds (ADR-0004 decision 8). It is part of the schema the engine ships, so it is written with no batch.
INSERT INTO categories (id, name, folded_name, kind) VALUES
    (1, 'Groceries', 'groceries', 'spending'),
    (2, 'Dining out', 'dining out', 'spending'),
    (3, 'Housing', 'housing', 'spending'),
    (4, 'Utilities', 'utilities', 'spending'),
    (5, 'Transportation', 'transportation', 'spending'),
    (6, 'Health', 'health', 'spending'),
    (7, 'Insurance', 'insurance', 'spending'),
    (8, 'Shopping', 'shopping', 'spending'),
    (9, 'Entertainment', 'entertainment', 'spending'),
    (10, 'Travel', 'travel', 'spending'),
    (11, 'Subscriptions', 'subscriptions', 'spending'),
    (12, 'Education', 'education', 'spending'),
    (13, 'Personal care', 'personal care', 'spending'),
    (14, 'Gifts and donations', 'gifts and donations', 'spending'),
    (15, 'Fees and charges', 'fees and charges', 'spending'),
    (16, 'Taxes', 'taxes', 'spending'),
    (17, 'Paycheck', 'paycheck', 'income'),
    (18, 'Interest and dividends', 'interest and dividends', 'income'),
    (19, 'Other income', 'other income', 'income'),
    (20, 'Credit card payment', 'credit card payment', 'transfer'),
    (21, 'Transfer between accounts', 'transfer between accounts', 'transfer'),
    (22, 'Savings and investments', 'savings and investments', 'transfer');
