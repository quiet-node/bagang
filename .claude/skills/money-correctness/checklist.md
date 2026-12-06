# Money correctness checklist

Walk this list before a commit and in a review. Each line names the rule it checks in [SKILL.md](SKILL.md). A search that finds something is a lead to read, not a verdict.

## Searches

Run from the repository root. Each search uses extended regular expressions (`grep -E`), so `|` separates alternatives.

- `grep -rnE '\bf(32|64)\b|as f(32|64)|\.round\(' src`: no floating point near money (ADR-0023 decision 24, ADR-0026 decision 16).
- `grep -rnE '(wrapping|saturating|overflowing)_(add|sub|mul|neg)' src`: an overflow is an error, never a wrapped value (ADR-0023 decision 26).
- `grep -rnE 'impl (std::ops::)?(Add|Sub|Neg|Mul|Sum)(<| for)' src`: the cents type offers only checked arithmetic (ADR-0023 decision 26).
- `grep -rniE '(update|delete from) +journal' src`: journal entries are never updated or deleted (ADR-0003 decision 2).
- `grep -rniE 'on delete cascade' src`: no table uses `ON DELETE CASCADE` (ADR-0023 decision 16).
- `grep -rniE 'real|float|double|numeric' src | grep -iE 'create table|alter table'`: no column holds money as a floating-point number (ADR-0023 decision 21).

## Questions a search cannot answer

- Does every amount enter through the one cents type, parsed from its decimal text (ADR-0023 decisions 24 and 26)?
- Is each source's sign mapped once, at the edge, as the table of ADR-0023 decision 23 says, with a test for that mapping?
- Is a transaction that is not in US dollars skipped and counted in the report (ADR-0023 decision 25)?
- Does every total use the one counted predicate, and does the pending line follow its exception (ADR-0023 decision 29, ADR-0025 decision 4)?
- Is each journal entry written in the same database transaction as its change, inside a batch (ADR-0003 decisions 1 and 4)?
- Can any client, agent, or owner path change an amount, a posted date, or a description (ADR-0003 decision 3)?
- Does a preview roll back and leave no journal entry (ADR-0025 decision 14)?
- Does undo follow ADR-0003 decisions 5 and 8 and ADR-0025 decisions 17 to 22?
- Were the required tests in SKILL.md written before the code (ADR-0026 decisions 13 and 26)?
