---
name: pr-review
description: Runs one review round of ADR-0027 on a pull request named by its number. Picks the panel from the pull request's class, starts each reviewer, the breaker, and the verifier as a fresh agent, runs the security check when its path list says so, counts the round, and posts the round comment. Use when the agent that leads the work reviews a pull request.
argument-hint: <pr-number>
arguments: pr
---

# Review round for pull request #$pr

One run of this skill is one round. The loop of [ADR-0027](../../../docs/decisions/0027-pull-request-review.md) decision 6 is the lead running it again after the author's fixes. The record wins over this skill: read ADR-0027 in full on `origin/main` before the first round of a session.

Placeholders: `<n>` is `$pr`. `<head>` and `<base>` are the full 40-character hashes pinned in step 2. `<dir>` is the review checkout made in step 5, and `<scratch-verifier>` and `<scratch-breaker>` are the scratch checkouts made there. Every `gh` command takes `--repo quiet-node/bagang`.

A user-level hook can rewrite what `git` and `gh` print (on the owner's machine, `rtk hook claude` does: it can print `ok` for no output, or nothing for a diff against `origin/main`, and it makes `git diff --quiet` exit 0 whatever the diff). So every check below that must print nothing, or must pass, tests an exit code, of a plumbing command such as `git diff-index`, whose exit code the hook keeps, or of `test -z "$(...)"` over output captured inside `$(...)`, which the hook does not rewrite, or reads `--json` output, and every range names pinned hashes. Run each command exactly as written.

Files of this skill, read when a step names them:

- [classes.md](classes.md): the class and the lenses.
- [reviewer-prompt.md](reviewer-prompt.md): the prompt for each reviewer.
- [breaker-prompt.md](breaker-prompt.md): the prompt for the breaker, on a test-first pull request.
- [verifier-prompt.md](verifier-prompt.md): the prompt for the verifier, every round.
- [round-comment.md](round-comment.md): the round comment, the contest comment, and the comment that records the owner's decision.
- [head-update-comment.md](head-update-comment.md): the comment for a push that only brings the branch up to date.

## 1. Who leads the round

"The author never acts as a reviewer, the breaker, or the verifier of its own change." (ADR-0027 decision 8)

The session that leads the round may be the author: it runs the steps and posts the comment, and it judges no finding. Every reviewer, the breaker, and the verifier is a new agent with fresh context (steps 7 and 9), never a fork, and the security check runs in a new Claude Code session (step 8). The lead copies each finding and each verdict as the agent returned it: it drops none, changes no grade, and adds no finding of its own.

## 2. Pin the head, and refuse a change to the review rules

1. `gh pr view <n> --repo quiet-node/bagang --json headRefOid`. Write down `headRefOid` as `<head>`, in full. The steps below read the change at `<head>`; step 10 checks that the pull request's head has not moved.
2. `git fetch origin main "pull/<n>/head"`, then `git cat-file -t <head>` must print `commit`. Write down `git rev-parse origin/main` as `<base>`, in full. The pull request's `baseRefOid` is not used: GitHub can leave it behind the default branch, and a head that has merged a newer default branch would then show the default branch's own commits as changes.
3. List the changed paths that touch a skill or the rules an agent session loads, compared without regard to case, and every symbolic link the pull request adds, deletes, or changes:

   ```sh
   git -c core.quotePath=false diff --no-renames --name-only <base>...<head> | grep -i -E '^"?\.claude/(skills|commands|rules|agents)(/|"?$)|/\.claude(/|"?$)|(^"?|/)(claude(\.local)?|agents)\.md"?$'
   git diff --no-renames --raw <base>...<head> | grep -E '^:([0-7]{6} )?120000 '
   ```

Run the harness-path check of [classes.md](classes.md) as well. Stop if either command prints anything, or if the check prints a line ending in `(symbolic link)`. The first command prints a path in `.claude/skills/`, `.claude/commands/`, `.claude/rules/`, or `.claude/agents/`, a path with a component named `.claude` below the repository root, or a `CLAUDE.md`, `CLAUDE.local.md`, or `AGENTS.md` at any depth, `.claude/CLAUDE.md` among them. Claude Code loads each of these instruction files from a folder once a session reads a file in it. A file in `.claude/commands/` makes the same slash command as a skill. The second prints each change with mode 120000, a symbolic link, on either side: a link can bring a `.claude` folder or an instruction file into the checkout under a name the first command does not see.

When you stop, say: "Pull request #<n> changes a skill, the rules an agent session loads, or a symbolic link, so this skill does not review it: it would run, or load, the change it reviews. The lead reviews it by hand (ADR-0027 decision 12), with the default branch's reviewer-prompt.md, breaker-prompt.md, verifier-prompt.md, and round-comment.md (`git show origin/main:.claude/skills/pr-review/<file>`), where the default branch has them, and with agents started from a session in a checkout of the default branch. No agent reads files in a checkout at the pull request's head, because the skills in that checkout load into a session that reads files there: agents read the change from the file that `git diff --output=<file> <base>...<head>` writes, with `<file>` in a new folder from `mktemp -d`, and each changed file in full with `git show <head>:<path>`."

Then check that the skills and the rules of this session are the default branch's. The command stops on any tracked file that differs from `origin/main`, on any tracked file flagged assume-unchanged or skip-worktree (`git diff-index` trusts the flag and would skip the file), and on any untracked or ignored path under `.claude/` or named `CLAUDE.md`, `CLAUDE.local.md`, or `AGENTS.md` at any depth, in any letter case, a nested repository under `.claude/` among them. It skips only `settings.local.json`, `.DS_Store`, and the worktree folders inside `.claude/worktrees/`, never a file placed directly in `.claude/worktrees/`. Run this command in the checkout where this session started and, when that checkout is a linked worktree, also in the main working tree: the parent folder of `git rev-parse --path-format=absolute --git-common-dir`. A session in a linked worktree loads settings, hooks, and skills from the main working tree. Each run must print `same`; otherwise stop and run the skill from the main working tree, at `origin/main`. An owner's own `CLAUDE.local.md` stops the skill too: its text would load into every reviewer.

```sh
git update-index -q --refresh; git diff-index --quiet origin/main -- && test -z "$(git ls-files -v | grep -E '^([a-z]|S) ')" && test -z "$( { git status --porcelain --ignored --untracked-files=all -- ':(icase).claude/' ':(exclude,glob,icase)**/settings.local.json' ':(exclude,glob,icase)**/.DS_Store'; git status --porcelain --ignored --untracked-files=all -- ':(icase)CLAUDE.md' ':(icase)CLAUDE.local.md' ':(icase)AGENTS.md' ':(glob,icase)**/CLAUDE.md' ':(glob,icase)**/CLAUDE.local.md' ':(glob,icase)**/AGENTS.md'; } | grep -i -v -E '^(!!|[?][?]) \.claude/worktrees/[^./][^/]*/')" && echo same
```

`.claude/` is listed by its own `git status` call: in one call with the `**/` name patterns, git drops an untracked nested repository below `.claude/`. `git status --ignored` lists each ignored worktree folder as one line ending in `/`. The `grep` drops only those lines: a folder in `.claude/worktrees/` whose name does not start with a dot. A file there, or a `.claude` folder there, still stops the skill.

Also stop if a `CLAUDE.md`, `CLAUDE.local.md`, or `AGENTS.md`, in any letter case, is in a folder above the main working tree: Claude Code loads those too. The owner's own `~/.claude/` folder is user configuration, not part of this check.

## 3. Check that the review may run now

Follow ADR-0027 decision 13. Run the harness-path check of [classes.md](classes.md) to tell whether the pull request changes product code.

- No product code: CI is green on `<head>` (`gh pr checks <n> --repo quiet-node/bagang --json name,state --jq '.[] | select(.name == "required") | .state'` prints `SUCCESS`, and `gh pr view <n> --repo quiet-node/bagang --json headRefOid --jq .headRefOid` still prints `<head>`), or a comment on the pull request holds the recorded stand-in of ADR-0026 decision 27 for `<head>`. Otherwise stop: the review waits.
- Product code: the tests and coverage are in the pull request. Otherwise stop.
- Product code that closes a milestone ticket: the body says `Closes #<t>`, and `<t>` is listed in ADR-0021 decision 12 as `origin/main` has it, or `gh issue view <t> --repo quiet-node/bagang --json labels --jq '.labels[].name'` prints `owner-trial`. Then a comment by the owner must also confirm the trial on a named commit. Otherwise stop. List each commit after the confirmed one that changes behavior the owner tried: the round comment names it, and the merge waits for a new trial. A `Part of #<t>` slice, and any other pull request, needs no trial. A pull request with no product code that closes a milestone ticket is reviewed once CI is green, as the first item says; its merge waits for the owner's trial (CLAUDE.md, Merge rules).

## 4. Count the round, and gather the fixes and the contests

1. `gh pr view <n> --repo quiet-node/bagang --json comments`. Find every comment whose first line starts with `## Review round`. Every comment is posted from the owner's account, so the author login does not tell a round apart: only that heading does. After the owner's decision (a `## After round` comment), the owner names the next step, and the lead follows it.
2. This round's number is one more than the highest earlier `## Review round` number, or 1 if there is none.
3. "There is no cap on rounds, and the count never restarts." (ADR-0027 decision 6) If the latest round's result is `**Split or redesign.**`, run this round only on a redesign of the same pull request; a split opens new pull requests, each reviewed from round 1.
4. A whole-change round is round 1, or the round after a `**Split or redesign.**` result. It reviews the whole change, `<base>...<head>`, with the scope and the security range that its files give a whole-change round. Its number still counts: the result of step 11 follows the round number, since the count never restarts (ADR-0027 decision 6). Every other round is a fix round. In every round after round 1, write down the head named by the latest `## Review round` comment as `<since>`, since the verifier checks the fixes in every round after round 1 (ADR-0027 decision 4), a redesign round included. A fix round reads the fix commits, `<since>..<head>`, in full, plus every function and every test function they add or change and the helpers those tests call. List the fix commits for the verifier: `git rev-list --parents --format='%s' <since>..<head> ^<base>`; a commit with two parents, one on the default branch, is a merge of the default branch, not a fix.
5. Find every comment whose first line starts with `## Contest` posted after the latest `## Review round` comment. Each is a contest by the author of one confirmed defect (template in [round-comment.md](round-comment.md)). "The author may contest a confirmed defect once" (ADR-0027 decision 5): a second contest of the same defect is listed in the round comment as not heard, and does not go to the verifier. An upheld contest refutes the defect; a rejected one leaves it open, and it is listed again under the defects the pull request owns.
6. Gather every item of earlier round comments that is still open: each product choice and open claim that no `## After round` comment has settled, each defect the pull request owns that neither the fixes nor the contests of this round carry, and each drafted ticket the owner has not filed. Each item but the tickets goes to the verifier again as an open item (step 9), with any test committed since to decide it. The tickets do not go to the verifier. Every item stays in each round comment until it is settled.

## 5. Make the review checkout

Every agent reads the pull request at `<head>`. `/security-review` reviews the diff between its session's checkout and `origin/HEAD`, so the checkout's HEAD must be `<head>`. The verifier, and the breaker on a test-first pull request, write scratch tests, each in a scratch checkout of its own, never in `<dir>`.

```sh
git rev-parse --verify origin/HEAD || git remote set-head origin --auto
git worktree add --detach ".claude/worktrees/review-<n>-<first 12 characters of head>" <head>
git worktree add --detach ".claude/worktrees/review-<n>-<first 12 characters of head>-verifier" <head>
```

On a test-first pull request, also make the breaker's, in the same folder as the others. The class comes from step 6, which needs only `<base>`, `<head>`, and the ticket, so decide it before this step when unsure: `git worktree add --detach ".claude/worktrees/review-<n>-<first 12 characters of head>-breaker" <head>`. Use the absolute path of each folder in the prompts.

Step 2 stopped every pull request that changes a path in `.claude/skills/`, `.claude/commands/`, `.claude/rules/`, or `.claude/agents/`, a path with a component named `.claude` below the root, a `CLAUDE.md`, `CLAUDE.local.md`, or `AGENTS.md` at any depth, or a symbolic link. So every skill, command, rule, agent, and instruction file in `<dir>` and in each scratch checkout at `<head>` is the same file as at the merge base, a commit of the default branch, never one from the pull request. With the step 2 check of the main working tree, which covers `.claude/worktrees/` itself and the folders above, the skills and rules that load when an agent reads files in `<dir>` are therefore the default branch's, as of the merge base.

Then run `cd <dir> && git rev-parse HEAD` as a command of its own, so that the session, and each agent started after it, works in `<dir>`. The output must be `<head>`.

## 6. Decide the class and the lenses

Follow [classes.md](classes.md). Write down the classes, the reason for each, the list of lenses, whether the breaker joins (test-first class only), whether the security check runs and why (its section in classes.md, with the command's output), and the model of each agent from the table in step 7. Every lens of each class is on the panel; the correctness lens appears once.

## 7. Start the reviewers and the breaker

For each lens, start one agent with the Agent tool, `subagent_type: general-purpose`, and the `model` of its lens from the table below, filled from [reviewer-prompt.md](reviewer-prompt.md). On a test-first pull request, start the breaker the same way, filled from [breaker-prompt.md](breaker-prompt.md) with `{scratch}` set to `<scratch-breaker>`. Start them all in one message so they run in parallel, with the security check of step 8 when it runs, and wait for every result.

**Skill's own rule** (CLAUDE.md, Models): every agent is started with an explicit `model`. Never omit it: an omitted `model` can be inherited from the lead's session. A replacement agent gets the same model.

| `model` | Agent |
| --- | --- |
| `opus` | the verifier, the breaker, the security check, data and money integrity, gate weakening, and correctness when the pull request is in the test-first or harness class |
| `sonnet` | tests and simplicity, records, and correctness when the pull request is a standard code change in neither of those classes |

- Never fork the conversation for an agent: a fork inherits this session's history, and an agent "starts with fresh context" (ADR-0027 decision 1).
- Every lens runs `/code-review high <n>`.
- For each agent, write down the exact model ID on the last line of its answer (`Model: ...`) and the tokens the Agent tool reports when it returns (`subagent_tokens`). The round comment records both (ADR-0027 decision 7). When an agent gives no model ID, write the `model` it was started with and `ID not reported`.

Collect the findings. Drop none, whatever their grade. A reviewer or the breaker that answers `Empty diff:` does not void the round: find out why, fix the cause, and start a new agent for that seat only. Keep every finding the others returned.

## 8. Run the security check

Only when step 6 says it runs. "The check runs in a Claude Code session whose working folder is a checkout at the head, so it reviews that commit and can start its own sub-tasks." (ADR-0027 decision 15) A subagent can do neither: its shell does not start in `<dir>`, and it cannot start sub-tasks, which is why the security seat ran degraded in #130, #146, and #157. So run it as a new Claude Code session, started in `<dir>`, with the Bash tool and `run_in_background: true`:

```sh
cd <dir> && test "$(git rev-parse HEAD)" = "<head>" && test "$(git rev-parse origin/HEAD)" = "$(git rev-parse origin/main)" && o="$(mktemp -d)" && echo "$o" && claude -p --model opus --output-format json --disallowedTools Edit Write NotebookEdit -- "/security-review" > "$o/security.json"; echo "exit $?"
```

It takes several minutes: on #146's head `c1499c98bea2c0bbb012ec949adea995314e982f` it ran 7 minutes, reviewed that commit's diff, and started its own sub-tasks. The project's stop hook also runs in that session, so its result can name a failing test; that is a finding like any other. The command prints the folder `<o>` before it starts the session. When it ends, it must print `exit 0`; otherwise the check did not run: find out why, and run it again. Read `<o>/security.json` with `jq`: `.result` holds the findings, and `.modelUsage` holds each model ID with its input, output, and cache tokens, which the round comment records. `.is_error` must be `false`. Each finding in `.result` goes to the verifier, whole, like a reviewer's. A result that says the diff is empty, or that it reviewed no change, is not a run: find out why, and run it again.

## 9. Start the verifier

Every round, with or without findings: "One more agent, on Opus, runs every round." (ADR-0027 decision 4) Start it the same way, `model: opus`, filled from [verifier-prompt.md](verifier-prompt.md) with `{scratch}` set to `<scratch-verifier>`, every finding of the reviewers, the breaker, and the security check, numbered, whatever its grade, the open items of earlier rounds from step 4, the fix commits of step 4, and the contests of step 4. It is never a reviewer or the breaker of the round.

Copy each verdict as the verifier returned it. A verdict that names no command and no quoted line is no verdict. A verifier that answers `Empty diff:`, or gives no verdict for a finding, an open item, a fix, or a contest, does not void the round: find out why, then start a new verifier the same way with each item that has no verdict. No finding is dropped.

## 10. Check that no agent changed the branch

- `gh pr view <n> --repo quiet-node/bagang --json headRefOid --jq .headRefOid` is still `<head>`.
- `git -C <dir> rev-parse HEAD` is `<head>`, and `test -z "$(git -C <dir> status --porcelain)" && echo clean` prints `clean`.

If any check fails, the round is void: post nothing, find out what changed the branch, leave the review checkout and remove it and the scratch checkouts as step 11.3 does, and start the round again. The removal comes first, so the retry does not fail on an existing folder.

## 11. Post the round comment

1. Fill [round-comment.md](round-comment.md). The result follows ADR-0027 decisions 3 and 6:
   - **Clean** when no defect the pull request owns is open, no claim is open, no product choice waits on the owner, and every other defect has its ticket.
   - **Waiting on the owner** when nothing the pull request owns is open, or the only owned defects open need a product choice of the owner to fix (ADR-0027 decision 3), but a product choice, an open claim, or a ticket to file waits on the owner. A ticket to file is a drafted ticket for a defect the pull request does not own. The harness ticket that adds a module to the security path list of [classes.md](classes.md) is drafted in the round comment and does not hold the result. For each defect the pull request does not own, the lead drafts a ticket in the round comment; the owner files it, since agents act only on issues the owner wrote. A money or count defect gets the `money-loss` label.
   - **Not clean** when a defect the pull request owns is open, in round 1 or 2, other than one whose fix needs a product choice of the owner. A fix whose test did not fail before it, or a defect with no fix and no upheld contest, counts as an open defect, listed again under the defects the pull request owns. Any item that also waits on the owner is listed too, and is sent to the owner now.
   - **Split or redesign** when a defect the pull request owns is still open after round 3: in round 3 or later, the result would be Not clean. An owned defect whose fix needs a product choice of the owner waits on the owner instead. It never counts as clean with a follow-up issue.
2. Run `mktemp -d` and note the absolute folder it prints. Write the comment to `round.md` in that folder, outside the repository, and post it with `gh pr comment <n> --repo quiet-node/bagang --body-file <that folder>/round.md`. Never pass the comment as inline text.
3. Leave `<dir>`: `cd` back to the checkout where this session started, then `git worktree remove --force <dir>`, and the same for `<scratch-verifier>` and, when it exists, `<scratch-breaker>`.

## 12. After the round

- Not clean: hand each owned defect to the author with the verifier's reproduction. "Every fix of a behavior defect commits its reproducing test, which fails, in a commit before the fix." (ADR-0027 decision 5) The author may contest a confirmed defect once, with a `## Contest` comment. Record any decision of the owner on an item this round sent to the owner with the `## After round` template. Run this skill again on the new head.
- Waiting on the owner: the owner decides each product choice and open claim, and files each drafted ticket. Record the decision from the template in [round-comment.md](round-comment.md). When the decision settles every item with no change to the code, the round counts as clean for its head (ADR-0027 decision 6); a change to the code needs a new round.
- Split or redesign: the lead splits the pull request into smaller ones, each reviewed from round 1, or redesigns it on the same pull request, reviewed whole in its next round (ADR-0027 decision 6).
- Clean: the merge pins `<head>` with `--match-head-commit`, as ADR-0021 decision 21 rule 8 sets out. Any later push needs a new round, except a push that only merges the default branch into the branch, with no conflict to resolve: for that push, follow [head-update-comment.md](head-update-comment.md).
