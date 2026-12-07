---
name: pr-review
description: Runs one review round of ADR-0027 on a pull request named by its number. Picks the panel from the pull request's class, starts each reviewer and the skeptic as a fresh agent, counts rounds against the cap, and posts the round comment. Use when the agent that leads the work reviews a pull request.
argument-hint: <pr-number>
arguments: pr
---

# Review round for pull request #$pr

One run of this skill is one round. The loop of [ADR-0027](../../../docs/decisions/0027-pull-request-review.md) decision 6 is the lead running it again after the author's fixes. The record wins over this skill: read ADR-0027 in full on `origin/main` before the first round of a session.

Placeholders: `<n>` is `$pr`. `<head>` and `<base>` are the full 40-character hashes pinned in step 2. `<dir>` is the review checkout made in step 5. Every `gh` command takes `--repo quiet-node/bagang`.

A user-level hook can rewrite what `git` and `gh` print (on the owner's machine, `rtk hook claude` does: it can print `ok` for no output, or nothing for a diff against `origin/main`, and it makes `git diff --quiet` exit 0 whatever the diff). So every check below that must print nothing, or must pass, tests an exit code, of a plumbing command such as `git diff-index`, whose exit code the hook keeps, or of `test -z "$(...)"` over output captured inside `$(...)`, which the hook does not rewrite, or reads `--json` output, and every range names pinned hashes. Run each command exactly as written.

Files of this skill, read when a step names them:

- [classes.md](classes.md): the class and the lenses.
- [reviewer-prompt.md](reviewer-prompt.md): the prompt for each reviewer.
- [skeptic-prompt.md](skeptic-prompt.md): the prompt for the skeptic.
- [round-comment.md](round-comment.md): the round comment, and the comment after a stop at the cap.
- [head-update-comment.md](head-update-comment.md): the comment for a push that only brings the branch up to date.

## 1. Refuse to run as the author

"The author never acts as a reviewer or as the skeptic of its own change." (ADR-0027 decision 8)

If this session wrote, edited, or committed any part of pull request #<n>, it is the author: stop and say "This session wrote pull request #<n>, so it cannot run its review."

## 2. Pin the head, and refuse a change to the review rules

1. `gh pr view <n> --repo quiet-node/bagang --json headRefOid`. Write down `headRefOid` as `<head>`, in full. The steps below read the change at `<head>`; step 9 checks that the pull request's head has not moved.
2. `git fetch origin main "pull/<n>/head"`, then `git cat-file -t <head>` must print `commit`. Write down `git rev-parse origin/main` as `<base>`, in full. The pull request's `baseRefOid` is not used: GitHub can leave it behind the default branch, and a head that has merged a newer default branch would then show the default branch's own commits as changes.
3. List the changed paths that touch a skill or the rules an agent session loads, compared without regard to case, and every symbolic link the pull request adds, deletes, or changes:

   ```sh
   git -c core.quotePath=false diff --no-renames --name-only <base>...<head> | grep -i -E '^"?\.claude/(skills|commands|rules|agents)(/|"?$)|/\.claude(/|"?$)|(^"?|/)(claude(\.local)?|agents)\.md"?$'
   git diff --no-renames --raw <base>...<head> | grep -E '^:([0-7]{6} )?120000 '
   ```

Run the harness-path check of [classes.md](classes.md) as well. Stop if either command prints anything, or if the check prints a line ending in `(symbolic link)`. The first command prints a path in `.claude/skills/`, `.claude/commands/`, `.claude/rules/`, or `.claude/agents/`, a path with a component named `.claude` below the repository root, or a `CLAUDE.md`, `CLAUDE.local.md`, or `AGENTS.md` at any depth, `.claude/CLAUDE.md` among them. Claude Code loads each of these instruction files from a folder once a session reads a file in it. A file in `.claude/commands/` makes the same slash command as a skill. The second prints each change with mode 120000, a symbolic link, on either side: a link can bring a `.claude` folder or an instruction file into the checkout under a name the first command does not see.

When you stop, say: "Pull request #<n> changes a skill, the rules an agent session loads, or a symbolic link, so this skill does not review it: it would run, or load, the change it reviews. The lead reviews it by hand (ADR-0027 decision 12), with the default branch's reviewer-prompt.md, skeptic-prompt.md, and round-comment.md (`git show origin/main:.claude/skills/pr-review/<file>`), and with agents started from a session in a checkout of the default branch. No agent reads files in a checkout at the pull request's head, because the skills in that checkout load into a session that reads files there: agents read the change from the file that `git diff --output=<file> <base>...<head>` writes, with `<file>` in a new folder from `mktemp -d`, and each changed file in full with `git show <head>:<path>`."

Then check that the skills and the rules of this session are the default branch's. The command stops on any tracked file that differs from `origin/main`, on any tracked file flagged assume-unchanged or skip-worktree (`git diff-index` trusts the flag and would skip the file), and on any untracked or ignored path under `.claude/` or named `CLAUDE.md`, `CLAUDE.local.md`, or `AGENTS.md` at any depth, in any letter case, a nested repository under `.claude/` among them. It skips only `settings.local.json`, `.DS_Store`, and the worktree folders inside `.claude/worktrees/`, never a file placed directly in `.claude/worktrees/`. Run this command in the checkout where this session started and, when that checkout is a linked worktree, also in the main working tree: the parent folder of `git rev-parse --path-format=absolute --git-common-dir`. A session in a linked worktree loads settings, hooks, and skills from the main working tree. Each run must print `same`; otherwise stop and run the skill from the main working tree, at `origin/main`. An owner's own `CLAUDE.local.md` stops the skill too: its text would load into every reviewer.

```sh
git update-index -q --refresh; git diff-index --quiet origin/main -- && test -z "$(git ls-files -v | grep -E '^([a-z]|S) ')" && test -z "$( { git status --porcelain --ignored --untracked-files=all -- ':(icase).claude/' ':(exclude,glob,icase)**/settings.local.json' ':(exclude,glob,icase)**/.DS_Store'; git status --porcelain --ignored --untracked-files=all -- ':(icase)CLAUDE.md' ':(icase)CLAUDE.local.md' ':(icase)AGENTS.md' ':(glob,icase)**/CLAUDE.md' ':(glob,icase)**/CLAUDE.local.md' ':(glob,icase)**/AGENTS.md'; } | grep -i -v -E '^(!!|[?][?]) \.claude/worktrees/[^./][^/]*/')" && echo same
```

`.claude/` is listed by its own `git status` call: in one call with the `**/` name patterns, git drops an untracked nested repository below `.claude/`. `git status --ignored` lists each ignored worktree folder as one line ending in `/`. The `grep` drops only those lines: a folder in `.claude/worktrees/` whose name does not start with a dot. A file there, or a `.claude` folder there, still stops the skill.

Also stop if a `CLAUDE.md`, `CLAUDE.local.md`, or `AGENTS.md`, in any letter case, is in a folder above the main working tree: Claude Code loads those too. The owner's own `~/.claude/` folder is user configuration, not part of this check.

## 3. Check that the review may run now

Follow ADR-0027 decision 13. Run the harness-path check of [classes.md](classes.md) to tell whether the pull request changes product code.

- No product code: CI is green on `<head>` (`gh pr checks <n> --repo quiet-node/bagang --json name,state --jq '.[] | select(.name == "required") | .state'` prints `SUCCESS`, and `gh pr view <n> --repo quiet-node/bagang --json headRefOid --jq .headRefOid` still prints `<head>`), or a comment on the pull request holds the recorded stand-in of ADR-0026 decision 27 for `<head>`. Otherwise stop: the review waits.
- Product code: a comment by the owner confirms the trial on a named commit, and the tests and coverage are in the pull request. Otherwise stop. List each commit after the confirmed one that changes behavior the owner tried: the round comment names it, and the merge waits for a new trial.

## 4. Count the round

1. `gh pr view <n> --repo quiet-node/bagang --json comments`. Find every comment whose first line starts with `## Review round` and every one that starts with `## After round`. Every comment is posted from the owner's account, so the author login does not tell a round from an owner's decision: only these headings do.
2. This round's number is one more than the highest earlier `## Review round` number, or 1 if there is none.
3. Its count toward the cap is the number of `## Review round` comments that did not end clean, after the last `## After round` comment that records the owner choosing more fixes. If this round does not end clean, it adds 1. "After 3 rounds that do not end clean, the work stops and goes to the owner with the open findings. ... After the owner chooses more fixes, the count restarts at 0." (ADR-0027 decision 6)
4. If the count of step 4.3, before this round, is already 3 or more, stop: the work waits for the owner, whatever result the latest `## Review round` comment states.

## 5. Make the review checkout

Every agent reads the pull request at `<head>`. `/security-review` reviews the diff between the session's checkout and `origin/HEAD`, so the checkout's HEAD must be `<head>`.

```sh
git rev-parse --verify origin/HEAD || git remote set-head origin --auto
git worktree add --detach ".claude/worktrees/review-<n>-<first 12 characters of head>" <head>
```

Step 2 stopped every pull request that changes a path in `.claude/skills/`, `.claude/commands/`, `.claude/rules/`, or `.claude/agents/`, a path with a component named `.claude` below the root, a `CLAUDE.md`, `CLAUDE.local.md`, or `AGENTS.md` at any depth, or a symbolic link. So every skill, command, rule, agent, and instruction file in `<dir>` is the same file as at the merge base, a commit of the default branch, never one from the pull request. With the step 2 check of the main working tree, which covers `.claude/worktrees/` itself and the folders above, the skills and rules that load when an agent reads files in `<dir>` are therefore the default branch's, as of the merge base.

Then run `cd <dir> && git rev-parse HEAD` as a command of its own, so that the session, and each agent started after it, works in `<dir>`. The output must be `<head>`.

## 6. Decide the class and the lenses

Follow [classes.md](classes.md). Write down the classes, the reason for each, and the list of lenses. Every lens of each class is on the panel; the correctness lens appears once.

## 7. Start the reviewers

For each lens, start one agent with the Agent tool, `subagent_type: general-purpose`, filled from [reviewer-prompt.md](reviewer-prompt.md). Start them in one message so they run in parallel, and wait for every result.

- Never fork the conversation for a reviewer: a fork inherits this session's history, and a reviewer "starts with fresh context" (ADR-0027 decision 1).
- Every lens except security runs `/code-review high <n>`. The security lens runs `/security-review`.

Collect the findings. Drop none. Each finding has a file and line, a concrete failure, and one level. A reviewer that answers `Wrong checkout:` or `Empty diff:` voids the round: post nothing, find out why the checkout was wrong, leave the review checkout and remove it as step 10.3 does, with `git worktree remove --force <dir>`, and start the round again.

## 8. Start the skeptic

If there is at least one blocker or should-fix finding, start one more agent the same way, filled from [skeptic-prompt.md](skeptic-prompt.md), with every blocker and every should-fix finding, numbered. It is never one of the reviewers. Notes do not go to the skeptic.

A finding the skeptic confirms counts. A finding it refutes is listed with its reason, never dropped. A finding it downgrades to a note is listed with its original level and the skeptic's reason; a downgrade whose reason is not that the defect predates the change and the change does not make it worse (ADR-0027 decision 3) counts as confirmed at its original level. A skeptic that answers `Empty diff:`, or gives no verdict for a finding, does not void the round: find out why, then start a new skeptic the same way with every blocker and should-fix finding that has no verdict. No finding a reviewer returned is dropped.

## 9. Check that no agent changed the branch

- `gh pr view <n> --repo quiet-node/bagang --json headRefOid --jq .headRefOid` is still `<head>`.
- `git -C <dir> rev-parse HEAD` is `<head>`, and `test -z "$(git -C <dir> status --porcelain)" && echo clean` prints `clean`.

If any check fails, the round is void: post nothing, find out what changed the branch, leave the review checkout and remove it as step 10.3 does, with `git worktree remove --force <dir>`, and start the round again. The removal comes first, so the retry does not fail on an existing folder.

## 10. Post the round comment

1. Fill [round-comment.md](round-comment.md). The result is clean when it has no confirmed blocker and no confirmed should-fix finding. If it is not clean and, with this round, the count of step 4.3 is 3 or more, use the stopped result.
2. Run `mktemp -d` and note the absolute folder it prints. Write the comment to `round.md` in that folder, outside the repository, and post it with `gh pr comment <n> --repo quiet-node/bagang --body-file <that folder>/round.md`. Never pass the comment as inline text.
3. Leave `<dir>`: `cd` back to the checkout where this session started, then `git worktree remove <dir>`.

## 11. After the round

- Not clean, below the cap: hand the confirmed blockers and should-fix findings to the author. "The author fixes every confirmed blocker and every confirmed should-fix finding." (ADR-0027 decision 5) Run this skill again on the new head.
- Stopped at the cap: the work goes to the owner. When the owner decides, post that decision as a comment whose first line is `## After round <number>`, from the second template in [round-comment.md](round-comment.md).
- Clean: the merge pins `<head>` with `--match-head-commit`, as ADR-0021 decision 21 rule 8 sets out. Any later push needs a new round, except a push that only merges the default branch into the branch, with no conflict to resolve: for that push, follow [head-update-comment.md](head-update-comment.md).
