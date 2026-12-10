-- Step 9: each rule's matching form as the engine now folds it (ADR-0004 decisions 1 and 3, issue #133).

-- The engine folded a capital sharp S (ẞ) to ß, and ß to ss, so a second fold changed the form. It now folds ẞ to ss, and no other character folds differently. The earlier fold wrote ß only for ẞ, so replacing each ß with ss gives the form the engine now writes. Two rules in force whose forms become equal break the unique index, and the upgrade stops with nothing saved. The owner accepted that: no released database holds rules, since they arrived in step 6 after v0.0.2, so only a development database can hold two such rules.
DROP TRIGGER rules_keep_their_facts;

UPDATE rules SET folded_text = replace(folded_text, 'ß', 'ss')
WHERE instr(folded_text, 'ß') > 0;

-- A rule keeps its text and the batch that made it. A correction changes its category, and its undo is recorded once.
CREATE TRIGGER rules_keep_their_facts
BEFORE UPDATE ON rules
WHEN NEW.id IS NOT OLD.id
    OR NEW.text IS NOT OLD.text
    OR NEW.folded_text IS NOT OLD.folded_text
    OR NEW.created_batch_id IS NOT OLD.created_batch_id
    OR (OLD.undone_by_batch_id IS NOT NULL AND NEW.undone_by_batch_id IS NOT OLD.undone_by_batch_id)
BEGIN
    SELECT RAISE(ABORT, 'a rule keeps its text and its batch, and records its undo once');
END;
