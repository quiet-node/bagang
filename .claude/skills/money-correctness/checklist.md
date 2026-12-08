# Money correctness checklist

Walk this list before a commit and in a review. The checklist passes only when each question below is answered by reading the changed code. A search is a lead, never a proof: an empty search result proves nothing, because a statement split across lines or written another way can escape it. Every hit is read; a hit is not a verdict either.

## Questions

- Does any amount pass through `f32` or `f64`, or get rounded (ADR-0023 decision 24, ADR-0026 decision 16)?
- Does every amount enter through the one cents type, parsed from its decimal text, with more than two decimal places refused (ADR-0023 decisions 24 and 26)?
- Does the cents type implement no arithmetic operator trait (`Add`, `Sub`, `Neg`, `Mul`, `Div`, `Rem`, `Sum`, `Product`, or an `Assign` form), and does every method on it use checked arithmetic, never a wrapping, saturating, or overflowing form (ADR-0023 decision 26)?
- Is every amount column `INTEGER` holding an `i64` count of cents (ADR-0023 decision 21)?
- Is each source's sign mapped once, at the edge, as the table of ADR-0023 decision 23 says, with a test for that mapping?
- From a sync or an OFX or QFX import, is a transaction that is not in US dollars left unstored and counted as skipped in the report? For a CSV file, is a command that names no currency refused, and is any stated currency other than `USD` refused with `currency_not_usd`, with nothing from the file stored (ADR-0023 decision 25, ADR-0024 decisions 5 and 7)?
- Does every total use the one counted predicate, does the pending line follow its exception, and does the work queue list uncategorized transactions that are not marked as a duplicate and have a live link, pending or posted (ADR-0023 decision 29, ADR-0025 decision 4)?
- Is each journal entry written in the same database transaction as its change, inside a batch, in a transaction that takes the write lock when it begins (ADR-0003 decisions 1 and 4, ADR-0011 decision 4)?
- Is the journal never updated or deleted, with no `UPDATE`, `DELETE`, `INSERT OR REPLACE`, or `REPLACE INTO` on journal entries (the last two delete the existing row), and is a correction a new entry (ADR-0003 decision 2)?
- Does no table use `ON DELETE CASCADE`, and does nothing the journal refers to disappear (ADR-0023 decision 16)?
- Can any client, agent, or owner path change any bank fact of ADR-0023 decision 4: "the account, the amount, the posted date, Plaid's authorized date when present, and the description as received" (ADR-0003 decision 3)?
- Does a preview roll back and leave no journal entry (ADR-0025 decision 14)?
- Does undo follow ADR-0003 decisions 5 and 8 and ADR-0025 decisions 17 to 22?
- Where ADR-0026 decision 13 makes the change test first, was every test of the change written before its code (ADR-0026 decision 26)?

## Helper searches

Run the whole block from the repository root in one shell. `find` lists every `.rs`, `.toml`, and `.sql` file outside the top-level `target`, `.git`, and `.claude` folders, so a folder that does not exist yet needs no special case, and a source folder named `target` under `src/` is still read. `find` runs the `grep` program itself, so the searches print the same in a plain shell and in Claude Code's Bash tool, where `grep` and `find` are shell functions. Each matches a type or keyword alone, so a line break cannot hide it, and a search with `-A` prints the lines after each hit, where a split statement names its table. The block was checked against planted hits, single-line and split across lines, with the macOS `find` and grep (BSD grep 2.6.0) and with the `grep` and `find` shell functions of Claude Code's Bash tool loaded; it uses only options that GNU `find` and grep also have (`-path`, `-prune`, `-type`, `-name`, `-exec ... {} +`; `-n`, `-H`, `-E`, `-i`, `-w`, `-A`).

```sh
s() { find . \( -path ./target -o -path ./.git -o -path ./.claude \) -prune -o -type f \( -name '*.rs' -o -name '*.toml' -o -name '*.sql' \) -exec grep -nHE "$@" {} +; }
s -w 'f32|f64|round'                                 # floating point and rounding
s -i 'wrapping|saturating|overflowing'               # wrapped or clamped arithmetic
s 'impl(<[^>]*>)? [A-Za-z:]*(Add|Sub|Neg|Mul|Div|Rem|Sum|Product)(Assign)?' # operator traits
s -iw 'real|float|double|numeric|decimal'            # column types other than INTEGER
s -iw -A2 'update|delete|replace'                    # every UPDATE, DELETE, and REPLACE, with the table on the lines that follow
s -iw 'cascade'                                      # ON DELETE CASCADE
```
