# Comment for a push that only brings the branch up to date

"The clean round must cover the last commit of the pull request: any push after it needs a new round, except a push that only merges the default branch into the branch, with no conflict to resolve." That push needs a green CI run, or its recorded stand-in of ADR-0026 decision 27, "and no new round, and the agent that leads the work records the new head's full hash in a comment." (ADR-0027 decision 7)

`<clean>` is the full hash named by the last clean round. `<new>` is the full head hash now (`gh pr view <n> --repo quiet-node/bagang --json headRefOid --jq .headRefOid`).

## Checks

Run `git fetch origin main "pull/<n>/head"`, then:

1. `git rev-list --parents -n 1 <new>` prints three hashes: `<new>`, `<clean>`, and a second parent `<p2>`. Any other shape is not a merge of the default branch into the reviewed commit: run a new round.
2. `git merge-base --is-ancestor <p2> origin/main` exits 0: the second parent is on the default branch.
3. `git merge-tree --write-tree <clean> <p2>` exits 0 and prints the same tree as `git rev-parse '<new>^{tree}'`: the merge had no conflict and nothing was added to it.
4. CI is green on `<new>` (`gh pr checks <n> --repo quiet-node/bagang` shows `required` as `pass`), or a comment holds the recorded stand-in of ADR-0026 decision 27 for `<new>`.

If check 1, 2, or 3 fails, the push needs a new round. If check 4 fails, wait for CI.

## Template

Write it to a file outside the repository and post it with `gh pr comment <n> --repo quiet-node/bagang --body-file <file>`.

```markdown
## Head brought up to date

The clean round on `<clean>` stands. The only push after it merges the default branch into the branch with no conflict to resolve (ADR-0027 decision 7).

- New head: `<new, all 40 characters>`
- Parents: `<clean>` and `<p2>`, which is on the default branch.
- `git merge-tree --write-tree <clean> <p2>` gives the tree of the new head: no conflict, nothing added.
- CI: <link to the green run on the new head, or to the comment that holds its recorded stand-in>.

The merge pins `<new>` with `--match-head-commit`.
```
