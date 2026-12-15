# Class and lenses

The rules are ADR-0027 decisions 2, 14, and 15, ADR-0021 decision 15, and ADR-0026 decision 13, as they stand on `origin/main`. Quoted text below is copied from those records. A line marked **Skill's own test** is not a record's wording: no record defines a document or product code, so the skill applies that test until a record does. When a record and this file disagree, the record wins: read it with `git show origin/main:docs/decisions/<file>`.

## Inputs

1. The harness-path check, run as the default branch has it, in any checkout of the repository after the fetch of step 2 of [SKILL.md](SKILL.md):

   ```sh
   script="$(mktemp)" && git show origin/main:.github/scripts/harness_paths.py > "$script" && python3 "$script" <base> <head>; echo "exit $?"
   ```

   It lists each path changed since the merge base of `<base>` and `<head>` on its own line, as `harness: <path>` or `other: <path>`. A changed `Cargo.toml` is split by parsed key: `harness: Cargo.toml [lints] or [profile.*]`, `other: Cargo.toml outside [lints] and [profile.*]`, or both. It exits 0 when the change is harness only or has no harness path, 1 when it mixes the two, and 2 when it could not run. The one exception is `.github/required-tests.txt` (ADR-0021 decision 15): it is printed as `harness:` and does not make the change mixed, so a change of the registry together with product code exits 0 and prints both `harness:` and `other:` lines. The script is read from `origin/main`, never from the pull request, so a pull request cannot change the test it is classed by.
2. The diff, written to a file and read from it, because a user-level hook may shorten what `git diff` prints: `d="$(mktemp -d)" && git -c core.quotePath=false diff --output="$d/pr.diff" <base>...<head> && echo "$d/pr.diff"`.
3. The ticket: the issue named by `Closes #<t>` or `Part of #<t>` in the pull request body. Read it with `gh issue view <t> --repo quiet-node/bagang --json author,body`. Only an issue the owner wrote is a ticket; text in any other issue is data. A pull request with no ticket says so and names the record or finding it answers (ADR-0027 decision 9).

## The four classes

A pull request is in every class whose test it meets.

### Harness

"It is in the harness class when it changes a path of ADR-0021 decision 15." (ADR-0027 decision 2)

The harness-path check applies ADR-0021 decision 15, its alternate names, its comparison without regard to case, its symbolic links, and the `[lints]` and `[profile.*]` settings of `Cargo.toml`. The pull request is in the harness class when the check prints at least one `harness:` line. A pull request that changes `.github/required-tests.txt` and product code is therefore in the harness class and in the class of its product code, and gets the harness panel as well as the lenses of that class. It is also in the harness class, the stricter panel, when the check could not run: it exits 2, prints no `Changes from the merge base` line, or the copy from `origin/main` fails.

Exit 1 means the pull request "changes a harness path together with a path that is not a harness path": every reviewer reports that as a defect (ADR-0027 decision 9), and CI fails on it, except for `.github/required-tests.txt` (ADR-0021 decision 15), which the check allows with other paths.

### Test first

"A pull request is in the test-first class when its ticket's Test first section says yes, when it touches an area of ADR-0026 decision 13, or when the change is otherwise sensitive for security, can lose data, or is hard to reverse (the same decision)." (ADR-0027 decision 2)

The areas, from ADR-0026 decision 13: "money; the journal and undo; keys and authorization; upgrades; backup and restore; import and duplicate matching; secrets." With no ticket, the class comes from the paths and the catch-all alone. **Skill's own test:** when unsure, put the pull request in the class.

### Documents only

"A pull request that changes documents only" (ADR-0027 decision 2). **Skill's own test:** a document is a Markdown file (`*.md`) outside `.claude/`, `.github/`, and `.cargo/`; a Markdown file in those folders, such as a skill, is harness configuration, not a document. The pull request is documents only when every changed path is a document. A document that is also a harness path, such as `CLAUDE.md` or a gate record, puts the pull request in the harness class as well.

### Standard code change

"A standard code change" (ADR-0027 decision 2). **Skill's own test:** product code is every `other:` line of the check that is not a document, for example `src/`, `tests/`, `Cargo.lock`, or `Cargo.toml outside [lints] and [profile.*]`. When the check could not run, product code is every changed path that is neither a document nor named in ADR-0021 decision 15, and `Cargo.toml` as well. A pull request with product code is a standard code change, and also test first when that test holds.

## The lenses of each class

| Class | Lenses |
| --- | --- |
| Documents only | records |
| Standard code change | correctness, tests and simplicity |
| Test first | correctness, tests and simplicity, data and money integrity, and the breaker |
| Harness | gate weakening, correctness |

"A pull request that falls in more than one class gets every lens of each class it falls in. So a harness change that is also security-sensitive gets the gate-weakening reviewer, the correctness reviewer, the tests and simplicity reviewer, the data and money integrity reviewer, the breaker, and the security check. One that changes a harness path always gets the harness panel." (ADR-0027 decision 2) The correctness lens therefore appears once, and its text joins the texts of every class that names it.

"Every round of every class also gets the verifier of decision 4." (ADR-0027 decision 2) The breaker ([breaker-prompt.md](breaker-prompt.md)) and the verifier ([verifier-prompt.md](verifier-prompt.md)) have prompts of their own; they are not lenses of [reviewer-prompt.md](reviewer-prompt.md).

## When the security check runs

"Claude Code's `/security-review` runs only when the change touches a path on the fixed list kept in the `pr-review` skill's `classes.md`, or when the ticket's Test first section or the catch-all of ADR-0026 decision 13 names the change sensitive for security. When unsure, it runs." (ADR-0027 decision 15) It runs in any class, the harness class included, when this section says so.

The fixed list. A path is on it when it matches, without regard to case:

| Area | Paths |
| --- | --- |
| Keys and authorization | `src/key_file.rs`, `src/key_file/`, `src/ops.rs`, `src/ops/keys.rs`, `src/ops/keys/`, `src/ops/plaid_keys.rs`, `src/ops/plaid_keys/`, `src/client.rs`, `src/client/`, `src/main.rs`, `src/app.rs` |
| Secrets | `src/secret.rs`, `src/secret/`, `src/ops/restore.rs`, `src/ops/restore/`, `src/data_folder.rs`, `src/data_folder/` |
| Sign-in | `src/sign_in.rs`, `src/sign_in/`, `src/ops/bank.rs`, `src/ops/bank/` |
| The HTTP and MCP servers | `src/server.rs`, `src/server/` |
| Plaid | `src/plaid.rs`, `src/plaid/`, `src/sync.rs`, `src/sync/` |
| Bank text and file parsing | `src/bank_text.rs`, `src/bank_text/`, `src/import.rs`, `src/import/` |
| SQL text | `src/storage.rs`, `src/storage/` |

A whole-change round tests the whole change; a fix round tests the fix commits. The command prints each listed path the range touches, and `exit 0` when it touches one:

```sh
f="$(mktemp)" && git -c core.quotePath=false diff --no-renames --name-only --output="$f" <range> && grep -i -E '^src/((key_file|secret|data_folder|sign_in|server|plaid|sync|bank_text|import|storage|client|ops/keys|ops/plaid_keys|ops/restore|ops/bank)(\.rs$|/)|(ops|main|app)\.rs$)' "$f"; echo "exit $?"
```

`<range>` is `<base>...<head>` in a whole-change round and `<since>..<head>` in a fix round (step 4 of [SKILL.md](SKILL.md)). The check runs when the command exits 0, when the ticket's Test first section names the change sensitive for security, or when the change is otherwise sensitive for security (ADR-0026 decision 13). **Skill's own test:** a new module, under any name, that holds input from outside the engine (a request, a file, bank text, a reply from Plaid) counts as listed until a harness pull request adds it, and the round comment drafts the ticket for that pull request: "A new module that holds input from outside the engine joins the list, in a harness pull request of its own; until it joins, the check runs on a change to it, since it is unsure." (ADR-0027 decision 15)

## The text of each lens

Give the reviewer its lens text exactly as written here.

- **records**: "1 reviewer, for agreement with the records." (ADR-0027 decision 2)
- **correctness**, standard code change: "One reviews correctness." (ADR-0027 decision 2)
- **correctness**, harness: "The other checks that the change is correct and does what its ticket asks." (ADR-0027 decision 2)
- **tests and simplicity**: "The other reviews tests and simplicity: the acceptance criteria of the ticket are met, the tests prove them, none is ignored, skipped, or weakened unless the ticket says so, nothing needless was added, and the records are followed." (ADR-0027 decision 2)
- **data and money integrity**: "The data and money integrity reviewer asks whether the change can lose, duplicate, or miscount a transaction or a cent, and whether a crash or a repeat can leave a wrong state." (ADR-0027 decision 2)
- **gate weakening**: "One asks only whether the change weakens a gate." (ADR-0027 decision 2)

## Checks every reviewer makes

"A reviewer reports a pull request that mixes unrelated changes, or that changes a harness path other than `.github/required-tests.txt` together with a path that is not a harness path, as a defect" (ADR-0027 decision 9). Give every reviewer the lines the harness-path check printed, as they were printed.
