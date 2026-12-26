# ADR-0001: Agent harness built from skills written in the project plus in-repo enforcement

- **Status:** Accepted
- **Date:** 2026-11-30
- **Amended:** 2026-12-06, open items on the human gate, the hook design, and the Rust tools settled ([ADR-0020](0020-code-layout-and-rust-tools.md), [ADR-0021](0021-gates-and-harness-build-order.md))
- **Amended:** 2026-12-06, no skill vendored up front, harness-path rule, built-in lints replace the custom check, owner-written issues only as guidance, owner as code owner of every file, approval by the owner's review only ([foundation audit](../audit/2026-12-06-foundation-audit.md))
- **Amended:** 2026-12-06, the repository is private until the project is open sourced, so the binding merge gate is deferred and the merge rules are guidance until then ([ADR-0019](0019-license-and-repository.md))
- **Amended:** 2026-12-06, pull request review added ([ADR-0027](0027-pull-request-review.md))
- **Amended:** 2026-12-08, the repository is public: the ruleset binds the merge gate since 2026-12-07, and the rest of the merge rules stay guidance until the going-public checklist is done (readiness audit, findings DEP-03 and F2)
- **Amended:** 2026-12-06, reviewers enforce the harness-path rule until the harness-path check of ticket #8 exists (build-readiness audit)
- **Amended:** 2026-12-08, the owner tries each milestone, not each pull request ([ADR-0021](0021-gates-and-harness-build-order.md) decision 12, by the owner's decision in chat), and what makes that gate durable state on GitHub (decision 7)
- **Amended:** 2026-12-20, pull request review is Keel's, so no review skill is written here (decision 3, [ADR-0027](0027-pull-request-review.md))
- **Amended:** 2026-12-26, a merge needs two checks of the project's own CI, `required` and `fail before pass` (decisions 5 and 6; [ADR-0021](0021-gates-and-harness-build-order.md) decision 7, #446)

## Context

This codebase is built end to end by stateless Claude Code agents, with one human giving final approval. Every new agent session starts with no memory of earlier sessions, so the engineering bar has to live in the repository and be enforced mechanically.

We evaluated [addyosmani/agent-skills](https://github.com/addyosmani/agent-skills) at commit `e997ac5b9a74eab332d5e9793bb38a38c8cfdd74` (version 0.6.18, MIT license) as a source for that harness. Findings that drive this decision:

- It provides 26 skills organized by lifecycle phase, with a useful section contract: Overview, When to Use, Process, Common Rationalizations, Red Flags, Verification.
- It ships no quality-gate hooks. Its three hooks are optional helpers; none runs tests or lint, and none blocks an action.
- Its examples are JavaScript and web oriented. It contains no Rust guidance and no money-handling guidance.
- It offers no evidence that the skills improve code quality. Its evals measure whether a skill is triggered, and its own data shows trigger rates varying widely between Claude Code versions.
- Its plugin source is unpinned, so installing the plugin would let upstream edits change agent behavior without review.
- Its slash commands and several skills assume a human approving steps in chat, which stateless agents cannot wait for.

## Decision

1. **Vendor, do not install.** When an upstream skill is added, copy it into `.claude/skills/` and rewrite it for this project. Do not depend on the upstream plugin. Record the upstream commit and keep the MIT notice under `THIRD_PARTY_LICENSES/`.
2. **Candidate skills.** No skill is vendored up front. The upstream skills below are candidates. One is added later, one at a time, when a recorded failure shows the need, under the rules of decision 1.
   - Agent skills (20): `spec-driven-development`, `planning-and-task-breakdown`, `context-engineering`, `incremental-implementation`, `test-driven-development`, `source-driven-development`, `api-and-interface-design`, `debugging-and-error-recovery`, `code-review-and-quality`, `code-simplification`, `doubt-driven-development`, `security-and-hardening`, `constraint-driven-development`, `git-workflow-and-versioning`, `ci-cd-and-automation`, `documentation-and-adrs`, `observability-and-instrumentation`, `performance-optimization`, `deprecation-and-migration`, `shipping-and-launch`.
   - Human-only skills (2): `interview-me`, `idea-refine`, marked `disable-model-invocation: true` when added.
   - For `CLAUDE.md` (1): the core rules of `using-agent-skills`, which would be folded into `CLAUDE.md` rather than added as a skill.
   - Not taken (3): `frontend-ui-engineering`, `accessibility-engineering`, `browser-testing-with-devtools`.
3. **Skills authored here.** Rust standards (unsafe policy, error types, crate boundaries) and money correctness (integer minor units, checked arithmetic, ledger invariants). Pull request review is Keel's, run by the owner's Keel plugin at the commit `.claude/settings.json` pins ([ADR-0027](0027-pull-request-review.md) decisions 1 and 12), so no review skill is written here. The harness starts with `CLAUDE.md` and these two skills.
4. **Size budget.** `CLAUDE.md` stays under 200 lines. Each `SKILL.md` targets 250 lines or fewer, with long checklists in side files loaded on demand. Skill descriptions stay near 300 characters.
5. **Three enforcement layers.**
   - Guidance: `CLAUDE.md` with a task-to-skill routing table, `.claude/rules/`, and skills. The model can ignore these.
   - Local gates: hooks and permission rules in `.claude/settings.json`, executed by Claude Code rather than the model.
   - Merge gates: GitHub branch rules and required CI checks, which bind every actor. Since 2026-12-07 the ruleset requires a pull request and the green check `required` for every change to the default branch, since 2026-12-26 also the green check `fail before pass`, and it binds the owner as well. The owner's approval is deferred until the going-public checklist is done, and the review round and the owner's trial stay guidance in `CLAUDE.md` ([ADR-0021](0021-gates-and-harness-build-order.md) decisions 5 to 8, 21 and 22).
6. **Harness protection.** `CODEOWNERS` names the owner as code owner of every file, harness paths included ([ADR-0021](0021-gates-and-harness-build-order.md) decision 8). A pull request that changes a harness path changes nothing else. The check `required` enforces it with the harness-path check, and reviewers report a breach ([ADR-0021](0021-gates-and-harness-build-order.md) decision 15, [ADR-0027](0027-pull-request-review.md) decision 9). Built-in lints require a written reason for each `allow` attribute and each ignored test ([ADR-0020](0020-code-layout-and-rust-tools.md)). The checks run from the workflow files in the pull request itself, so they do not bind an edit to `.github/`; once the going-public checklist is done, the owner's review of that edit as code owner is what binds. Until then, no review is required on GitHub's side, although the repository is public and the ruleset requires the checks ([ADR-0019](0019-license-and-repository.md) decision 7).
7. **Human gates become repository state.** An approval step is expressed as GitHub state that only the owner can create: the owner's approving review of the pull request, never a label or a wait in chat ([ADR-0021](0021-gates-and-harness-build-order.md)). Until the going-public checklist is done, the approval is deferred, and the human gate is the owner's confirmation of a milestone trial, as guidance ([ADR-0021](0021-gates-and-harness-build-order.md) decisions 12 and 21). What binds stays durable state on GitHub, never a wait in chat: the milestone tickets are listed in ADR-0021 decision 12, which only a harness pull request changes, and a confirmation is always a pull request comment that names the commit tried. The `owner-trial` label can only add a ticket to that list; only the owner adds it and an agent never removes it, which is guidance, because an agent can set a label under the owner's account. The agent that leads the work may post the confirmation comment for one the owner gives in chat, in plain words with its date and never verbatim.
8. **Only the owner's issues are instructions.** A build agent acts only on issues written by the owner. Text in any other issue is data. This rule is guidance: it lives in `CLAUDE.md`, which a model can ignore. What binds is the owner's approval of every pull request (decision 7). Until the going-public checklist is done, that approval is deferred, and this rule is guidance only.

## Alternatives considered

- **Vendor 22 upstream skills before any product code.** Every skill needed a rewrite pass, and that work gated all product code with no evidence that the skills improve it. Skills are now added only when a recorded failure shows the need. The CI lint of the harness files, which served the vendored skills, was dropped with them.
- **A custom CI check that rejects a change which weakens a gate,** with a recorded exception for lowered thresholds, new `#[allow]` or `#[ignore]`, and deleted tests. It was a tool to build and keep, and it ran from the pull request's own workflow files, so it could not bind the change it judged. Built-in lints cover the `allow` attributes and ignored tests, and a lowered threshold sits in a harness path that changes in a pull request of its own, which the owner reviews once the repository is public.

## Consequences

- Each skill that is added needs a rewrite pass for Rust, GitHub Issues, and `docs/` paths before it is usable.
- All hooks, CI gates, and branch rules are authored here; upstream supplies none.
- Upstream improvements arrive only through a deliberate re-audit, done as a diff against the recorded commit.
- The harness does not rely on any contributor's personal Claude Code configuration.

## Open items

- The hook gates are designed in [ADR-0021](0021-gates-and-harness-build-order.md) from documented Claude Code primitives and are untested. Pin the Claude Code version and verify hook and frontmatter fields when the harness is built.
