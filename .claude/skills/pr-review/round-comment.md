# Round comment

"Each round is recorded as one comment on the pull request. The comment names the full hash of the head commit it reviewed, and states which reviewers ran, the confirmed findings, the refuted findings with their reasons, and what was fixed." (ADR-0027 decision 7)

The lead fills the template below, writes it to a file outside the repository, and posts it with `gh pr comment <n> --repo quiet-node/bagang --body-file <file>`. The first line must stay `## Review round <number>`: step 4 of [SKILL.md](SKILL.md) counts rounds by that heading.

How to fill it:

- `<number>`: the round number of step 4. `<unclean>`: the count toward the cap of step 4, this round included when it does not end clean.
- Copy each finding's file, line, level, lens, and failure from the reviewer's answer. Shorten only the failure text, and keep its concrete input and wrong result.
- A finding the skeptic confirmed goes under Confirmed findings. A finding it refuted goes under Refuted findings, with the skeptic's reason. A finding it downgraded because the defect predates the change goes under Downgraded to notes, with its original level and the skeptic's reason; a downgrade for any other reason goes under Confirmed findings at its original level (step 8 of [SKILL.md](SKILL.md)). Every note a reviewer gave goes under Notes.
- What was fixed: for round 1, `Nothing: this is the first round.` For a later round, each of the pull request's own commits, `git rev-list --parents --format='%s' <previous round's head>..<head> ^<base>`, with the earlier finding it fixes. Each commit prints a line `commit <hash> <parent> ...` and then its full subject. A commit with two parents, one of them on the default branch, merges the default branch into the branch: it is listed as that merge, never as a fix. For product code, name each commit that changes behavior the owner tried; the merge waits until the owner has tried it.
- Result: one of the three results, as written.
- Write in plain English, with no em dash and no en dash.

## Template

```markdown
## Review round <number>

Commit reviewed: `<head, all 40 characters>`

Rounds that did not end clean since <the pull request was opened | the owner's decision of <link to the `## After round` comment>>: <unclean> of 3.

**Class:** <classes, each with its reason>.

**Reviewers (<count of lenses>, fresh context, none the author):** <lens> (`/code-review high <n>`); <lens> (`/security-review`); ... A separate skeptic agent tried to refute each blocker and should-fix finding.

### Confirmed findings (<count>)

- **<blocker | should fix>** `<path>:<line>` (<lens>): <failure>

### Refuted findings (<count>)

- `<path>:<line>` (<lens>): <failure> **Refuted:** <skeptic's reason>

### Downgraded to notes (<count>)

- `<path>:<line>` (<lens>, filed as **<blocker | should fix>**): <failure> **Predates the change:** <skeptic's reason>

### Notes (<count>)

- `<path>:<line>` (<lens>): <failure>

### What was fixed

- `<commit hash>` <subject>: fixes <the earlier finding>.

### Result

<one of:>
**Clean round** for this commit: no confirmed blocker and no confirmed should-fix finding.
Not clean. The author fixes every confirmed blocker and every confirmed should-fix finding, and the panel reviews the new state.
Stopped. Three rounds did not end clean, so the work goes to the owner with the open findings above (ADR-0027 decision 6). The owner decides how the work continues: more fixes, a split, or another approach.
```

Write `None.` under a heading that has nothing.

## After a stop

When the owner decides after a stopped round, the lead records the decision in its own comment, from a file, with this first line. The count toward the cap restarts at 0 only when the owner chooses more fixes.

```markdown
## After round <number>

Three rounds did not end clean, so under ADR-0027 decision 6 the work went to the owner. The owner's decision, given on <date>: <more fixes | a split | another approach, in the owner's words, with a link to where the owner gave it>. <For more fixes: The count toward the cap restarts at 0. The merge still needs a clean round on the last commit.>
```
