-- Step 11: each category's folded name as the engine now folds it (ADR-0023 decision 19, issue #140).

-- The engine folded a whole name upper case then lower case, so a capital sharp S (ẞ) folded to ß while ß folded to ss, and a sigma at the end of a word folded to ς. It now folds each character on its own, lower case, upper case, then lower case: ẞ folds to ss and every sigma to σ, and no other character folds differently. The earlier fold wrote ß only for ẞ and ς only for a final sigma, so replacing each ß with ss and each ς with σ gives the folded name the engine now writes. Two categories whose folded names become equal break the unique constraint, and the upgrade stops with nothing saved.
UPDATE categories SET folded_name = replace(replace(folded_name, 'ß', 'ss'), 'ς', 'σ')
WHERE instr(folded_name, 'ß') > 0 OR instr(folded_name, 'ς') > 0;
