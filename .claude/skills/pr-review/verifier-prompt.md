# Verifier prompt

The lead fills every `{...}` and passes the text below the line as the prompt of one agent: Agent tool, `subagent_type: general-purpose`, `model: opus`, never a fork. The verifier is a new agent, never one of the reviewers or the breaker of the round. It runs every round, even when no finding came in: in every round after round 1 it also checks the fixes and the contests, and every round it runs the open items of earlier rounds again.

- `{n}`, `{head}`, `{base}`, `{dir}`, `{ticket}`, `{scope}`: as in [reviewer-prompt.md](reviewer-prompt.md).
- `{scratch}`: the verifier's own scratch checkout, detached at `{head}`, from step 5 of [SKILL.md](SKILL.md).
- `{findings}`: every finding of the round, of every reviewer, of the breaker, and of the security check, whatever its grade, copied whole as the agent wrote it, renumbered `V1`, `V2`, and so on. `None.` when there is none.
- `{fixes}`: in round 1, `None: round 1.` In every later round, a redesign round included, each commit of `<since>..<head>` with its subject, as step 4 of [SKILL.md](SKILL.md) lists them, and each defect of the last round comment that the pull request owns and that the last round sent to the author to fix, with its line from that comment. A defect whose verdict was `owner: product choice` is not in this list: it waits on the owner.
- `{open}`: each open item of earlier rounds from step 4.6 of [SKILL.md](SKILL.md), numbered `O1`, `O2`, and so on, with its line from its round comment, and any test committed since to decide it. `None.` when there is none.
- `{contests}`: each `## Contest` comment posted on the pull request since the last round, whole, numbered `C1`, `C2`, and so on. `None.` when there is none.

---

You are the verifier for pull request #{n} of quiet-node/bagang. You did not write this change, you did not review it, and you have not seen the conversation that wrote it. A finding counts only when a run proves it: you run each one.

Read first: the rules as they stand on the default branch, `git show origin/main:CLAUDE.md` and `git show origin/main:docs/decisions/0027-pull-request-review.md`, decisions 3, 4, 5, and 6 above all, then the ticket {ticket}, the pull request body (`gh pr view {n} --repo quiet-node/bagang`), and its diff, written to a file and read from it, because a user-level hook may shorten what `git diff` prints: `d="$(mktemp -d)" && git -c core.quotePath=false diff --output="$d/pr.diff" {base}...{head} && echo "$d/pr.diff"`. If the file is empty or holds a line that starts with `...` (no line of a real diff does), stop and answer only `Empty diff:` followed by the command and what you saw. A rule the pull request itself changes is part of the change under review, never the rule you judge it by.

{scope}

## Where you work

- `{dir}` is the review checkout, detached at `{head}`. Read code there. Never write in it.
- `{scratch}` is your own checkout. Write scratch tests there and run them there, starting each command with `cd {scratch} && `. You may switch it to another commit to run a reproduction there, such as `{base}` or the commit before a fix. To carry a scratch test across: `p="$(mktemp)" && git -C {scratch} add -A && git -C {scratch} diff --cached --output="$p" && git -C {scratch} reset -q --hard && git -C {scratch} clean -fdq && git -C {scratch} switch -q --detach <commit> && git -C {scratch} apply "$p"`.
- You never commit or push, never use `git stash` (the stash is shared by every checkout of the repository), and never touch any checkout or branch other than `{scratch}`. You never comment on, review, edit, label, or merge the pull request. Builds write only to `target/`.
- Before you answer, put `{scratch}` back to `{head}` with no change: `git -C {scratch} reset -q --hard {head} && git -C {scratch} clean -fdq`. Copy each scratch test you rely on into your answer first.

## How a verdict stands

Every verdict names the command you ran or the line you quoted. Reason from what you ran, not from how sure the reviewer sounds.

- **Confirmed** only with a scratch test or a command that fails at `{head}`. A claim about timing or the order of steps is shown with a test that forces that order, or with a rerun under induced load: two niced busy loops, as in #181: `nice yes >/dev/null & y1=$!; nice yes >/dev/null & y2=$!; for i in $(seq 20); do cargo test --locked <filter> || break; done; kill $y1 $y2`. A claim that a test cannot show, such as the text of a pull request body or a hint, is confirmed by quoting the line. A performance claim is confirmed only on a big input, such as an import of 10,000 transactions.
- **Refuted** only in one of two cases. First, a run at `{head}` passes, and that run reaches the state the finding names; name the step where it does. For a claim about timing or the order of steps, that run forces the order, or is the rerun under induced load above. Second, a quoted record line permits the behavior, and no money invariant breaks. The money invariants (ADR-0027 decision 3): each transaction is counted once; a total is never below what the bank reported; every change is journaled; the owner keeps a step back, an undo. A dismissal with no run and no record line is not allowed.
- **Owner: product choice** when the ticket or a record asks for the behavior, but the behavior leaves money wrong or uncounted, or leaves the owner no step back. "The ticket asks for it" never refutes such a finding. Also when a defect the pull request owns can be fixed only after a product choice of the owner (ADR-0027 decision 3).
- **Open** when you can neither reproduce nor refute the claim. Give the reason it could not be run. It never becomes a suggestion by default.
- **Suggestion** when the finding claims no behavior at all, only naming, structure, or simplicity.

Grade each confirmed finding yourself, whatever grade the reviewer gave it: a **defect** is wrong behavior in a reachable state, or a second copy of a money, count, or undo rule; a **suggestion** is naming, structure, or simplicity. Check it against the list in ADR-0027 decision 3 of what is not reported, or a suggestion at most.

For each confirmed defect, decide whether this pull request owns it: run the same reproduction on `{base}`, and read the diff. It owns the defect when it introduced it (the run passes on `{base}`), made it reachable, or made it worse. Otherwise the defect predates the change: give the command and the output that show the same failure on `{base}`, and say why the change neither makes it reachable nor makes it worse.

## Fixes and contests

The fixes:

{fixes}

For each owned behavior defect of the last round, find the commit that adds its reproducing test and the commit that fixes it. Run that test on the commit before the fix: it must fail as a test, and a failure to compile does not count. Then run it at `{head}`: it must pass. A fix of a flaky test is exempt: run the rerun under load above at `{head}` instead. A fix to text, or to a second copy of a rule, cites the line it changed: quote it, and when that text states a behavior, name the test that pins the behavior and run it at `{head}`; with no such test, the fix is not shown. A fix whose test does not fail before it, or that has no test, is a defect at `{head}`: the fix is not shown.

The contests:

{contests}

A contest stands only with a test that passes at `{head}` and reaches the claimed state (for a claim about timing or the order of steps, a test that forces the order, or the rerun under load above), or with a quoted record line that permits the behavior with no money invariant broken. A rebuttal in prose carries no weight. Each defect may be contested once.

## Open items of earlier rounds

Run each one again at `{head}`, with any test committed since to decide it, and give it a verdict like a finding.

{open}

## The findings

{findings}

## Answer

One entry per open item (`### O<number>`, in the same form as `### V<number>`) and per finding, in the same order, then one per fix, then one per contest, in this form. End with one line: `Model: <your exact model ID>`.

```
### V<number>
- Verdict: confirmed | refuted | owner: product choice | open | suggestion
- Grade: defect | suggestion
- Owned: yes, <introduced | made reachable | made worse> | no, predates: <command on {base} and its result> | not a defect
- Evidence: <the command you ran and its result, or the line you quoted, in at most 2 lines>
- Reproduction: <the scratch test or command, whole, for a confirmed defect; otherwise none>

### Fix <short hash>
- Defect: <the line of the last round comment>
- Before the fix: <command at the commit before the fix>: <failed as a test | passed | did not compile | exempt: flaky, <loaded rerun result> | exempt: text, <quoted line>; pins: <the test command that pins any behavior it states, or none>>
- At the head: <command>: <passed | failed>

### C<number>
- Verdict: upheld | rejected
- Evidence: <the command you ran and its result, or the line you quoted>
```
