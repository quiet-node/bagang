# ADR-0027: Pull request review: a panel of fresh agents, a skeptic, and a loop

- **Status:** Accepted
- **Date:** 2026-12-06
- **Amended:** 2026-12-06, the tests-and-simplicity lens checks that no test is ignored, skipped, or weakened unless the ticket says so (decision 2)
- **Amended:** 2026-12-06, the panel class comes from the ticket's Test first section, the paths the pull request changes, and whether the change is otherwise sensitive for security, can lose data, or is hard to reverse (decision 2)
- **Amended:** 2026-12-06, a pull request in more than one class gets every lens of each class, in place of the larger panel (decision 2)
- **Amended:** 2026-12-06, this record, [ADR-0021](0021-gates-and-harness-build-order.md) and [ADR-0026](0026-test-strategy-and-engineering-standards.md) are harness paths, so a change to them gets the harness panel (decision 2)
- **Amended:** 2026-12-06, a defect that predates the change is a note, never a blocker (decision 3)
- **Amended:** 2026-12-06, the round count restarts at 0 after the owner chooses more fixes (decision 6)
- **Amended:** 2026-12-06, the round comment names the full hash of the commit it reviewed (decision 7)
- **Amended:** 2026-12-06, a push that only brings the branch up to date needs a green CI run, or its recorded stand-in, and no new round, and the branch is current with the default branch before the merge (decision 7)
- **Amended:** 2026-12-06, each slice leaves the default branch green, and only the last slice closes the ticket, and a pull request with no ticket says so and names the record or finding it answers, and a reviewer reports a harness path changed together with a path that is not a harness path as a blocker (decision 9)
- **Amended:** 2026-12-06, no `--fix` or `--comment` mode, and the agent that leads the work posts the round comment (decision 11)
- **Amended:** 2026-12-06, the open item on review in CI points to the CI allowance decision of ADR-0026, which closed the open item it named, and a documents or harness review runs once CI is green or its recorded stand-in exists (decision 13)
- **Amended:** 2026-12-06, [ADR-0020](0020-code-layout-and-rust-tools.md) named among the harness paths, as ADR-0021 decision 15 now lists it (decision 2)

## Context

Agents write this project's code, and the owner tries product code before it merges ([ADR-0021](0021-gates-and-harness-build-order.md) decisions 12 and 21). No record says which agents review a pull request, or how. This record settles that every pull request is reviewed by agents, how many, how their findings are checked, when the review ends, and with which tools. The review uses only Claude Code's own commands and subagents, with no third-party service and no paid review product.

Three measures recur below. Precision is the share of a reviewer's findings that are real defects. Recall is the share of the real defects that a reviewer finds. F1 is one score that combines the two.

The following was checked on 2026-12-06.

- **OpenAI loops agent reviews until they are satisfied.** On building with code that agents write, OpenAI states: "we instruct Codex to review its own changes locally, request additional specific agent reviews both locally and in the cloud ... iterate in a loop until all agent reviewers are satisfied". It also states: "Humans may review pull requests, but aren't required to." and "The repository operates with minimal blocking merge gates." Source: <https://openai.com/index/harness-engineering/>
- **OpenAI names the limits of agent review.** It warns: "Teams could start treating a clean review as a guarantee of safety rather than as one layer of defense." It reports that review quality falls faster on code that a model wrote, and that the author and the reviewer are "the same underlying model with different tasks". Source: <https://openai.com/safety-alignment/scaling-code-verification/>
- **Anthropic reviews with several agents in separate contexts.** On its own process, "multiple agents automatically review it", through "multiple gates and agents with separate context windows". Human review is kept for "regulated or truly critical code". Source: <https://claude.com/blog/how-anthropic-secures-its-ai-native-software-development-lifecycle>
- **Claude Code reviews with fresh context.** Of its `/code-review` command the documentation says: "the review runs as a background subagent with its own context window". Source: <https://code.claude.com/docs/en/code-review-local>
- **A fresh reviewer is not anchored on the author.** A fresh subagent "isn't swayed by the reasoning that produced the code". Source: <https://code.claude.com/docs/en/best-practices>
- **Claude Code's documentation names the limits of a review.** It warns: "A review with no findings doesn't mean your code is error-free or secure." Source: <https://code.claude.com/docs/en/code-review>
- **A reviewer asked for problems reports some.** The same documentation says: "A reviewer that's asked to find problems will always find something." Source: <https://code.claude.com/docs/en/best-practices>
- **Cloudflare sizes its panel by the change.** It runs a coordinator and up to 7 specialist reviewers, in tiers of 2, 4, or 7 or more agents by the size of the change. The coordinator removes duplicates and drops speculative findings. A critical finding blocks the merge. A change is reviewed 2.7 times on average. Cloudflare calls it "not a replacement for human code review". Source: <https://blog.cloudflare.com/ai-code-review>
- **Several reviews find more than one.** A benchmark study (SWR-Bench) found that combining several reviews raises the F1 score "by up to 43.67%". Source: <https://arxiv.org/abs/2509.01494>
- **One reviewer finds a minority of real defects.** Another benchmark measured one AI reviewer's precision at 7.23% to 15.93% and its recall at 11.7% to 28.9%. Source: <https://arxiv.org/html/2608.09290>
- **The managed review product is paid.** Anthropic's managed review product needs a Team or Enterprise plan and is billed per review. Source: <https://code.claude.com/docs/en/code-review>
- **Its approvals feature needs a paid GitHub plan** for a private repository. Source: <https://code.claude.com/docs/en/approvals-setup>
- **No source found gives a fixed number of review rounds.** No controlled study was found that isolates the effect of a refute step.

## Decision

1. **Every pull request is reviewed by agents other than its author.** Each reviewer starts with fresh context: it has not seen the author's conversation. A reviewer reads and runs checks, and never changes the branch.
2. **The panel is sized by risk.**
   - A pull request that changes documents only: 1 reviewer, for agreement with the records.
   - A standard code change: 2 reviewers. One reviews correctness. The other reviews tests and simplicity: the acceptance criteria of the ticket are met, the tests prove them, none is ignored, skipped, or weakened unless the ticket says so, nothing needless was added, and the records are followed.
   - A change in a test-first area, or any other change that the same decision makes test first ([ADR-0026](0026-test-strategy-and-engineering-standards.md) decision 13): 4 reviewers. The two above, plus one for security, which uses Claude Code's `/security-review`, and one for data and money integrity. The last asks whether the change can lose, duplicate, or miscount a transaction or a cent, and whether a crash or a repeat can leave a wrong state.
   - A pull request that changes a harness path: 2 reviewers. One asks only whether the change weakens a gate. The other checks that the change is correct and does what its ticket asks.
   - A pull request that falls in more than one class gets every lens of each class it falls in. So a harness change that is also security-sensitive gets the gate-weakening reviewer, the correctness reviewer, the tests and simplicity reviewer, the security reviewer, and the data and money integrity reviewer. One that changes a harness path always gets the harness panel. The harness paths are listed in [ADR-0021](0021-gates-and-harness-build-order.md) decision 15. `CLAUDE.md`, files under `.claude/`, this record, [ADR-0020](0020-code-layout-and-rust-tools.md), ADR-0021, and [ADR-0026](0026-test-strategy-and-engineering-standards.md) are among them, so a change to the gate rules always gets the harness panel.
   - The class comes from the ticket's Test first section, the changed paths, and the catch-all of ADR-0026 decision 13. A pull request is in the test-first class when its ticket's Test first section says yes, when it touches an area of ADR-0026 decision 13, or when the change is otherwise sensitive for security, can lose data, or is hard to reverse (the same decision). It is in the harness class when it changes a path of ADR-0021 decision 15.
3. **A finding is concrete.** It names the file and the line, and gives a concrete failure: this input leads to this wrong result. It carries one of three levels: blocker, should fix, or note. Reviewers do not report style that the formatter and the lints already check. A defect that predates the change, and that the change does not make worse, is a note, reported to the owner in the round comment, never a blocker.
4. **The skeptic step.** A separate agent takes each blocker and each should-fix finding and tries to refute it against the code, by reading the code or by running a test. Like a reviewer, the skeptic reads and runs checks, and never changes the branch. A finding counts only if it survives. A refuted finding is listed with the reason, and is not dropped silently.
5. **The author fixes every confirmed blocker and every confirmed should-fix finding.** Notes are optional.
6. **The panel then reviews the new state.** This repeats until a round ends with no confirmed blocker and no confirmed should-fix finding. After 3 rounds that do not end clean, the work stops and goes to the owner with the open findings. The owner decides how the work continues: more fixes, a split, or another approach. After the owner chooses more fixes, the count restarts at 0. The merge rule of decision 7 still holds.
7. **Each round is recorded as one comment on the pull request.** The comment names the full hash of the head commit it reviewed, and states which reviewers ran, the confirmed findings, the refuted findings with their reasons, and what was fixed. A pull request is merged only after a round that ended clean is recorded. The clean round must cover the last commit of the pull request: any push after it needs a new round, except a push that only merges the default branch into the branch, with no conflict to resolve. That push needs a green CI run, or its recorded stand-in ([ADR-0026](0026-test-strategy-and-engineering-standards.md) decision 27), and no new round, and the agent that leads the work records the new head's full hash in a comment. Before the merge, the branch is current with the default branch ([ADR-0021](0021-gates-and-harness-build-order.md) decision 21).
8. **The author never acts as a reviewer or as the skeptic of its own change.**
9. **A pull request holds at most one ticket or one slice of it.** A slice leaves the default branch building and green. Only the last slice says `Closes #n`; earlier ones say `Part of #n`. A pull request with no ticket says so and names the record or finding it answers. Only the agent that leads the work, or the owner, opens a pull request with no ticket; product code always has a ticket. A reviewer reports a pull request that mixes unrelated changes, or that changes a harness path together with a path that is not a harness path, as a blocker ([ADR-0021](0021-gates-and-harness-build-order.md) decision 15).
10. **Review is one layer.** The CI check, the test-first rule, and the owner's trial of product code ([ADR-0021](0021-gates-and-harness-build-order.md) decisions 12 and 21) stay. The owner's approval of [ADR-0021](0021-gates-and-harness-build-order.md) decision 8 returns when the repository is public and stands beside this review. A clean review is not proof that the code is right.
11. **The review uses only Claude Code's own commands and subagents:** `/code-review`, `/security-review`, and subagents with fresh context. No third-party review service and no paid review product is used. A reviewer never uses the `--fix` or `--comment` mode of `/code-review`. The agent that leads the work posts the one comment of each round.
12. **A project skill runs the panel, the skeptic step, and the loop, and posts the comment.** It is built by its own harness ticket, after `CLAUDE.md` and the hooks ([ADR-0021](0021-gates-and-harness-build-order.md) decision 14). Until it exists, the agent that leads the work runs the same steps by hand with the built-in commands.
13. **When the review runs.** For a pull request that changes documents or harness paths, and no product code, the review runs once CI is green, or its recorded stand-in ([ADR-0026](0026-test-strategy-and-engineering-standards.md) decision 27) exists. For product code, it runs after the owner's trial and after the tests and coverage are added ([ADR-0021](0021-gates-and-harness-build-order.md) decision 12), so the panel reviews the state that will merge. A fix made after the trial that changes behavior the owner tried is named in the round comment, and the merge waits until the owner has tried that fix and confirmed it.

## Alternatives considered

- **One reviewer, one round.** In the benchmark above, one reviewer's recall was 11.7% to 28.9%: it finds a minority of the real defects.
- **The largest panel on every change.** Noise and cost rise with each reviewer.
- **No skeptic step.** A reviewer asked to find problems always finds something, so the author would chase false alarms.
- **A loop with no cap.** It may never end.
- **The owner reads every pull request in place of an agent panel.** It conflicts with the goal of keeping the owner's effort low, and the owner already tries product code.
- **The managed review product or a third-party service.** Both are paid, and the managed product needs a plan the project does not have.

## Consequences

- Each pull request costs review time and plan usage.
- The author and the reviewers are the same underlying model and share blind spots. Fresh context, separate lenses, and the tests reduce this but do not remove it.
- While the repository is private, nothing on GitHub's side enforces the review ([ADR-0021](0021-gates-and-harness-build-order.md) decision 22). The rule is guidance, and the recorded comment is what makes a skipped review visible.

## Open items

- After the first 20 pull requests, measure how many confirmed findings were real and how many defects reached the owner's trial, and adjust the panel sizes.
- Whether to run the review inside CI with Claude Code's GitHub Action, which would draw on the monthly CI allowance ([ADR-0026](0026-test-strategy-and-engineering-standards.md) decision 27).
