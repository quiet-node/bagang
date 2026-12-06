---
name: pr-review
description: Runs one review round of ADR-0027 on a pull request named by its number. Picks the panel from the pull request's class, starts each reviewer and the skeptic as a fresh agent, counts rounds against the cap, and posts the round comment. Use when the agent that leads the work reviews a pull request.
argument-hint: <pr-number>
arguments: pr
---

# Review round for pull request #$pr

One run of this skill is one round. The loop of [ADR-0027](../../../docs/decisions/0027-pull-request-review.md) decision 6 is the lead running it again after the author's fixes. The record wins over this skill: read ADR-0027 in full on `origin/main` before the first round of a session.

Placeholders: `<n>` is `$pr`. `<head>` is the full 40-character head hash pinned in step 4. `<dir>` is the review checkout made in step 5. Every `gh` command takes `--repo quiet-node/bagang`.

Files of this skill, read when a step names them:

- [classes.md](classes.md): the class and the lenses.
- [reviewer-prompt.md](reviewer-prompt.md): the prompt for each reviewer.
- [skeptic-prompt.md](skeptic-prompt.md): the prompt for the skeptic.
- [round-comment.md](round-comment.md): the round comment, and the comment after a stop at the cap.
- [head-update-comment.md](head-update-comment.md): the comment for a push that only brings the branch up to date.

## 1. Refuse to run as the author

"The author never acts as a reviewer or as the skeptic of its own change." (ADR-0027 decision 8)

If this session wrote, edited, or committed any part of pull request #<n>, it is the author. The author's session may run this skill only if it does nothing but dispatch other agents and copy their output: it never reads the diff to judge it, never writes, merges, levels, or drops a finding, and never decides a skeptic verdict. If you cannot hold to that, stop and say: "This session wrote pull request #<n>, so it cannot run its review."

## 2. Refuse to review this skill with itself

Run `git fetch origin main` and then `gh pr diff <n> --repo quiet-node/bagang --name-only`. If the list has a path under `.claude/skills/pr-review/`, or `CLAUDE.md` with a change to its Review section, stop. That pull request is reviewed with the default branch's copy of this skill, or by hand with the built-in commands (ADR-0027 decision 12).

Then check that the copy you are running is the default branch's copy. In the checkout where this session started, `git diff --quiet origin/main -- .claude/skills/pr-review/` must exit 0, and `git status --porcelain -- .claude/skills/pr-review/` must print nothing. Otherwise the copy differs: stop and run the skill from a checkout of `origin/main`.

## 3. Check that the review may run now

Follow ADR-0027 decision 13. Use [classes.md](classes.md) to tell whether the pull request changes product code.

- No product code: CI is green on the head (`gh pr checks <n> --repo quiet-node/bagang` shows `required` as `pass`), or a comment on the pull request holds the recorded stand-in of ADR-0026 decision 27 for that head. Otherwise stop: the review waits.
- Product code: a comment by the owner confirms the trial on a named commit, and the tests and coverage are in the pull request. Otherwise stop. List each commit after the confirmed one that changes behavior the owner tried: the round comment names it, and the merge waits for a new trial.

## 4. Pin the head and count the round

1. `gh pr view <n> --repo quiet-node/bagang --json headRefOid,body,comments`. Write down `headRefOid` as `<head>`, in full.
2. Find every earlier comment whose first line starts with `## Review round` and every one that starts with `## After round`. Every comment is posted from the owner's account, so the author login does not tell a round from an owner's decision: only these headings do.
3. This round's number is one more than the highest earlier `## Review round` number, or 1 if there is none.
4. Its count toward the cap is the number of `## Review round` comments that did not end clean, after the last `## After round` comment that records the owner choosing more fixes. If this round does not end clean, it adds 1. "After 3 rounds that do not end clean, the work stops and goes to the owner with the open findings. ... After the owner chooses more fixes, the count restarts at 0." (ADR-0027 decision 6)
5. If the latest `## Review round` comment ends with the stopped result, and no `## After round` comment after it records the owner choosing more fixes, stop: the work waits for the owner.

## 5. Make the review checkout

Every agent reads the pull request at `<head>`. `/security-review` reviews the diff between the session's checkout and `origin/HEAD`, so the checkout's HEAD must be `<head>`.

```sh
git fetch origin main "pull/<n>/head"
git rev-parse --verify origin/HEAD || git remote set-head origin --auto
git worktree add --detach ".claude/worktrees/review-<n>-<first 12 characters of head>" <head>
```

Then run `cd <dir> && git rev-parse HEAD` as a command of its own, so that the session, and each agent started after it, works in `<dir>`. The output must be `<head>`.

## 6. Decide the class and the lenses

Follow [classes.md](classes.md). Write down the classes, the reason for each, and the list of lenses. Every lens of each class is on the panel; the correctness lens appears once.

## 7. Start the reviewers

For each lens, start one agent with the Agent tool, `subagent_type: general-purpose`, filled from [reviewer-prompt.md](reviewer-prompt.md). Start them in one message so they run in parallel, and wait for every result.

- Never fork the conversation for a reviewer: a fork inherits this session's history, and a reviewer "starts with fresh context" (ADR-0027 decision 1).
- Every lens except security runs `/code-review high <n>`. The security lens runs `/security-review`.

Collect the findings. Drop none. Each finding has a file and line, a concrete failure, and one level.

## 8. Start the skeptic

If there is at least one blocker or should-fix finding, start one more agent the same way, filled from [skeptic-prompt.md](skeptic-prompt.md), with every blocker and every should-fix finding, numbered. It is never one of the reviewers. Notes do not go to the skeptic.

A finding the skeptic confirms counts. A finding it refutes is listed with its reason, never dropped.

## 9. Check that no agent changed the branch

- `gh pr view <n> --repo quiet-node/bagang --json headRefOid --jq .headRefOid` is still `<head>`.
- `git -C <dir> rev-parse HEAD` is `<head>`, and `git -C <dir> status --porcelain` prints nothing.

If any check fails, the round is void: post nothing, find out what changed the branch, and start the round again.

## 10. Post the round comment

1. Fill [round-comment.md](round-comment.md). The result is clean when it has no confirmed blocker and no confirmed should-fix finding. If it is not clean and, with this round, 3 counted rounds have not ended clean, use the stopped result.
2. Run `mktemp -d` and note the absolute folder it prints. Write the comment to `round.md` in that folder, outside the repository, and post it with `gh pr comment <n> --repo quiet-node/bagang --body-file <that folder>/round.md`. Never pass the comment as inline text.
3. Leave `<dir>`: `cd` back to the checkout where this session started, then `git worktree remove <dir>`.

## 11. After the round

- Not clean, below the cap: hand the confirmed blockers and should-fix findings to the author. "The author fixes every confirmed blocker and every confirmed should-fix finding." (ADR-0027 decision 5) Run this skill again on the new head.
- Stopped at the cap: the work goes to the owner. When the owner decides, post that decision as a comment whose first line is `## After round <number>`, from the second template in [round-comment.md](round-comment.md).
- Clean: the merge pins `<head>` with `--match-head-commit`, as the Merge rules of `CLAUDE.md` set out. Any later push needs a new round, except a push that only merges the default branch into the branch, with no conflict to resolve: for that push, follow [head-update-comment.md](head-update-comment.md).
