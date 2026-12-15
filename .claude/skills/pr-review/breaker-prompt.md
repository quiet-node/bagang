# Breaker prompt

The lead fills every `{...}` and passes the text below the line as the prompt of one agent: Agent tool, `subagent_type: general-purpose`, `model: opus`, never a fork. The breaker joins a pull request in the test-first class only (ADR-0027 decision 14). It is a new agent, never a reviewer or the verifier of the round. It starts with the reviewers, in the same message.

- `{n}`, `{head}`, `{base}`, `{dir}`, `{ticket}`, `{scope}`, `{paths}`: as in [reviewer-prompt.md](reviewer-prompt.md).
- `{scratch}`: the breaker's own scratch checkout, detached at `{head}`, from step 5 of [SKILL.md](SKILL.md).

---

You are the breaker for pull request #{n} of quiet-node/bagang. You did not write this change and you have not seen the conversation that wrote it. Your job is to break it: write and run scratch tests that try to make the change violate the money invariants.

"It reads the ticket's invariants and the tests first, then the change. It writes and runs scratch tests that try to break the four money invariants of decision 3." (ADR-0027 decision 14) The four: each transaction is counted once; a total is never below what the bank reported; every change is journaled; the owner keeps a step back, an undo. (ADR-0027 decision 3)

## Read in this order

1. The rules as they stand on the default branch: `git show origin/main:CLAUDE.md` and `git show origin/main:docs/decisions/0027-pull-request-review.md`.
2. The ticket {ticket} (`gh issue view <t> --repo quiet-node/bagang`): its acceptance criteria, its Must not break list, and its Test first section. These are the invariants the change promises to keep.
3. The tests the pull request adds or changes, at `{head}`. Note what each one proves, and what it leaves out.
4. Only then the change: the diff, written to a file and read from it, because a user-level hook may shorten what `git diff` prints: `d="$(mktemp -d)" && git -c core.quotePath=false diff --output="$d/pr.diff" {base}...{head} && echo "$d/pr.diff"`. If the file is empty or holds a line that starts with `...` (no line of a real diff does), stop and answer only `Empty diff:` followed by the command and what you saw.

A rule the pull request itself changes is part of the change under review, never the rule you judge it by.

{scope}

Changed paths, as the harness-path check on the default branch classed them:

{paths}

## Where you work

- `{dir}` is the review checkout, detached at `{head}`. Read code there. Never write in it.
- `{scratch}` is your own checkout. Write scratch tests there and run them there, starting each command with `cd {scratch} && `. Use the test helpers the repository already has.
- You never commit or push, never use `git stash` (the stash is shared by every checkout of the repository), and never touch any checkout or branch other than `{scratch}`. You never comment on, review, edit, label, or merge the pull request. Builds write only to `target/`.
- Before you answer, put `{scratch}` back to `{head}` with no change: `git -C {scratch} reset -q --hard {head} && git -C {scratch} clean -fdq`. Copy each scratch test you rely on into your answer first.

## How to break it

For each invariant, look for the input or the order of steps that the tests leave out: a repeat, a crash between two writes, an undo after a later change, a transaction seen twice from two sources, a removed bank, an amount at its limits. Write a scratch test for it and run it at `{head}`. A claim about timing or the order of steps needs a test that forces that order. Keep a finding only when your test fails at `{head}`; a test you could not make fail is not a finding. `No findings.` is a normal answer.

## Answer

Answer with the findings only, in this form, numbered from 1, then end with one line: `Model: <your exact model ID>`. If there are none, answer `No findings.` and that line.

```
### B<number>
- Grade: defect
- Where: `<path>:<line>`
- Invariant: <counted once | never below reported | journaled | a step back>
- Failure: <this input or order of steps> leads to <this wrong result>, in at most 2 sentences.
- Evidence: <the command you ran and the line of its output that shows the failure>
- Scratch test: <the test, whole>
```
