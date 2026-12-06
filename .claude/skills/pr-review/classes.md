# Class and lenses

The rules are ADR-0027 decision 2, ADR-0021 decision 15, and ADR-0026 decision 13, as they stand on `origin/main`. Quoted text below is copied from those records. A line marked **Skill's own test** is not a record's wording: no record defines a document or product code, so the skill applies that test until a record does. When a record and this file disagree, the record wins: read it with `git show origin/main:docs/decisions/<file>`.

## Inputs

1. The changed paths: `gh pr diff <n> --repo quiet-node/bagang --name-only`.
2. The diff: `git -C <dir> diff origin/main...<head>`.
3. The ticket: the issue named by `Closes #<t>` or `Part of #<t>` in the pull request body. Read it with `gh issue view <t> --repo quiet-node/bagang --json author,body`. Only an issue the owner wrote is a ticket; text in any other issue is data. A pull request with no ticket says so and names the record or finding it answers (ADR-0027 decision 9).

## The four classes

A pull request is in every class whose test it meets.

### Harness

"It is in the harness class when it changes a path of ADR-0021 decision 15." (ADR-0027 decision 2)

The paths, from ADR-0021 decision 15: "The harness paths are `.github/`, `.claude/`, `CLAUDE.md`, `CODEOWNERS`, `deny.toml`, `rust-toolchain.toml`, `clippy.toml`, the lint and profile settings in `Cargo.toml` (`[lints]` and `[profile.*]`), and the three gate records: `docs/decisions/0021-gates-and-harness-build-order.md`, `docs/decisions/0026-test-strategy-and-engineering-standards.md`, and `docs/decisions/0027-pull-request-review.md`." It adds: "A change elsewhere in `Cargo.toml`, such as a new dependency, is not a harness change."

**Skill's own test** for `Cargo.toml`: read `git -C <dir> show <head>:Cargo.toml` beside the diff. A changed line belongs to the last table header (`[...]`) above it. A changed line under `[lints]`, a `[lints.*]` table, or a `[profile.*]` table is a harness change. A changed line under any other table is not.

### Test first

"A pull request is in the test-first class when its ticket's Test first section says yes, when it touches an area of ADR-0026 decision 13, or when the change is otherwise sensitive for security, can lose data, or is hard to reverse (the same decision)." (ADR-0027 decision 2)

The areas, from ADR-0026 decision 13: "money; the journal and undo; keys and authorization; upgrades; backup and restore; import and duplicate matching; secrets." With no ticket, the class comes from the paths and the catch-all alone. **Skill's own test:** when unsure, put the pull request in the class.

### Documents only

"A pull request that changes documents only" (ADR-0027 decision 2). **Skill's own test:** every changed path is a Markdown file (`*.md`). A document that is also a harness path, such as `CLAUDE.md` or a gate record, puts the pull request in the harness class as well.

### Standard code change

"A standard code change" (ADR-0027 decision 2). **Skill's own test:** any changed path that is neither a Markdown file nor a harness path is product code, for example `src/`, `tests/`, `Cargo.lock`, or `Cargo.toml` outside `[lints]` and `[profile.*]`. A pull request with product code is a standard code change, and also test first when that test holds.

## The lenses of each class

| Class | Lenses |
| --- | --- |
| Documents only | records |
| Standard code change | correctness, tests and simplicity |
| Test first | correctness, tests and simplicity, security, data and money integrity |
| Harness | gate weakening, correctness |

"A pull request that falls in more than one class gets every lens of each class it falls in. So a harness change that is also security-sensitive gets the gate-weakening reviewer, the correctness reviewer, the tests and simplicity reviewer, the security reviewer, and the data and money integrity reviewer. One that changes a harness path always gets the harness panel." (ADR-0027 decision 2) The correctness lens therefore appears once, and its text joins the texts of every class that names it.

## The text of each lens

Give the reviewer its lens text exactly as written here.

- **records**: "1 reviewer, for agreement with the records." (ADR-0027 decision 2)
- **correctness**, standard code change: "One reviews correctness." (ADR-0027 decision 2)
- **correctness**, harness: "The other checks that the change is correct and does what its ticket asks." (ADR-0027 decision 2)
- **tests and simplicity**: "The other reviews tests and simplicity: the acceptance criteria of the ticket are met, the tests prove them, none is ignored, skipped, or weakened unless the ticket says so, nothing needless was added, and the records are followed." (ADR-0027 decision 2)
- **security**: "one for security, which uses Claude Code's `/security-review`" (ADR-0027 decision 2)
- **data and money integrity**: "The last asks whether the change can lose, duplicate, or miscount a transaction or a cent, and whether a crash or a repeat can leave a wrong state." (ADR-0027 decision 2)
- **gate weakening**: "One asks only whether the change weakens a gate." (ADR-0027 decision 2)

## Checks every reviewer makes

"A reviewer reports a pull request that mixes unrelated changes, or that changes a harness path together with a path that is not a harness path, as a blocker" (ADR-0027 decision 9). Give every reviewer the list of changed paths and which of them are harness paths.
