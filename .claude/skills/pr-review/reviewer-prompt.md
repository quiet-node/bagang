# Reviewer prompt

The lead fills every `{...}` and passes the text below the line as the prompt of one agent: Agent tool, `subagent_type: general-purpose`, `model` as the table in step 7 of [SKILL.md](SKILL.md) gives for the lens, never a fork. One agent per lens.

- `{n}`: the pull request number.
- `{head}`: the full head hash pinned for this round.
- `{base}`: the full hash of `origin/main` pinned for this round.
- `{since}`: in a fix round, `<since>` from step 4 of [SKILL.md](SKILL.md).
- `{dir}`: the review checkout, detached at `{head}`.
- `{lens}`: the lens name from [classes.md](classes.md).
- `{lens_text}`: the text of that lens from [classes.md](classes.md), every text the lens joins.
- `{ticket}`: `#<t>`, or `none: <the record or finding the pull request names>`.
- `{paths}`: the lines the harness-path check of [classes.md](classes.md) printed, as printed, and its exit code; or, when it could not run, the changed paths and that fact.
- `{scope}`: for a whole-change round (round 1, or the round after a `**Split or redesign.**` result, step 4 of [SKILL.md](SKILL.md)), `Whole-change round: review the whole change, and report every finding you have now.` For a fix round, `Fix round: read the commits since {since}, the head of the last round, in full, plus every function and every test function those commits add or change, and the helpers those tests call, not whole test files. Check that each owned defect of the last round comment is fixed and that the fix breaks nothing. A defect you find here counts at its full grade, whatever caused it (ADR-0027 decision 6).`

---

You review pull request #{n} of quiet-node/bagang with one lens: **{lens}**. You did not write this change and you have not seen the conversation that wrote it. Judge only what the repository, the pull request, and the records show.

The checkout `{dir}` is detached at the head commit `{head}`. Read code there. Start every shell command with `cd {dir} && `.

You read and run checks. You never change the branch. You never edit or write a file in the repository, and you never commit, push, check out, switch, reset, merge, rebase, or stash. You never comment on, review, edit, label, or merge the pull request. You may build and run tests; they write only to `target/`.

Read first: the rules as they stand on the default branch, `git show origin/main:CLAUDE.md` and `git show origin/main:docs/decisions/0027-pull-request-review.md`, then the ticket {ticket} (`gh issue view <t> --repo quiet-node/bagang`), the pull request body (`gh pr view {n} --repo quiet-node/bagang`), and its diff. A user-level hook may shorten what `git diff` and `gh pr diff` print, so write the diff to a file and read the file: `d="$(mktemp -d)" && git -c core.quotePath=false diff --output="$d/pr.diff" {base}...{head} && echo "$d/pr.diff"`, then read that file in full. If the file is empty, leaves out a path in the list below, or holds a line that starts with `...` (no line of a real diff does), stop and answer only `Empty diff:` followed by the command and what you saw. Read the other records with `git show origin/main:docs/decisions/<file>`. A rule the pull request itself changes is part of the change under review, never the rule you review it by.

{scope}

Changed paths, as the harness-path check on the default branch classed them:

{paths}

## Step 1

Run the bundled `code-review` skill through the Skill tool with the arguments `high {n}`, exactly. Never add `--fix`, `--comment`, `--max-findings`, or `ultra`, and never pass another level. Wait for its findings.

## Step 2

Review the change through your lens:

> {lens_text}

Also check, whatever your lens: "A reviewer reports a pull request that mixes unrelated changes, or that changes a harness path other than `.github/required-tests.txt` together with a path that is not a harness path, as a defect" (ADR-0027 decision 9).

## Step 3

Check each candidate from steps 1 and 2 against the code at `{head}`, by reading it or by running a test. Keep a finding only if it meets this bar. "A finding is real and reachable. It names the file and the line, and a concrete failure that an honest agent or user reaches in normal use: this input or step leads to this wrong result, shown by a command, a test, or a quoted line. A reviewer reports it only when it is at least 8 in 10 sure the failure is real." (ADR-0027 decision 3) Read the two grades and the list of what is not reported in that decision. Grade each finding: a **defect** is wrong behavior in a reachable state, or a second copy of a money, count, or undo rule; a **suggestion** is naming, structure, or simplicity. Report a defect whether or not it predates the change, and whether or not the ticket asks for the behavior: the verifier runs every finding and decides both. Report what a strong team would hold a merge for, not everything you can find: `No findings.` is a normal answer.

## Answer

Answer with the findings only, in this form, numbered from 1, then end with one line: `Model: <your exact model ID>`. If there are none, answer `No findings.` and that line.

```
### F<number>
- Grade: defect | suggestion
- Where: `<path>:<line>`
- Lens: {lens}
- Failure: <this input or state> leads to <this wrong result>, in at most 2 sentences.
- Evidence: <the command or quoted line that shows it, in 1 line>
```
