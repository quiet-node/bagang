# ADR-0001: Agent harness built from vendored skills plus in-repo enforcement

- **Status:** Accepted
- **Date:** 2026-11-30
- **Amended:** 2026-12-06, open items on the human gate, the hook design, and the Rust tools settled ([ADR-0020](0020-code-layout-and-rust-tools.md), [ADR-0021](0021-gates-and-harness-build-order.md))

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

1. **Vendor, do not install.** Copy selected skills into `.claude/skills/` and rewrite them for this project. Do not depend on the upstream plugin. Record the upstream commit and keep the MIT notice under `THIRD_PARTY_LICENSES/`.
2. **Skill set.**
   - Agent skills (20): `spec-driven-development`, `planning-and-task-breakdown`, `context-engineering`, `incremental-implementation`, `test-driven-development`, `source-driven-development`, `api-and-interface-design`, `debugging-and-error-recovery`, `code-review-and-quality`, `code-simplification`, `doubt-driven-development`, `security-and-hardening`, `constraint-driven-development`, `git-workflow-and-versioning`, `ci-cd-and-automation`, `documentation-and-adrs`, `observability-and-instrumentation`, `performance-optimization`, `deprecation-and-migration`, `shipping-and-launch`.
   - Human-only skills (2): `interview-me`, `idea-refine`, marked `disable-model-invocation: true`.
   - Folded into `CLAUDE.md` (1): the core rules of `using-agent-skills`.
   - Not taken (3): `frontend-ui-engineering`, `accessibility-engineering`, `browser-testing-with-devtools`.
3. **Skills authored here.** Rust standards (unsafe policy, error types, crate boundaries) and money correctness (integer minor units, checked arithmetic, ledger invariants).
4. **Size budget.** `CLAUDE.md` stays under 200 lines. Each `SKILL.md` targets 250 lines or fewer, with long checklists in side files loaded on demand. Skill descriptions stay near 300 characters.
5. **Three enforcement layers.**
   - Guidance: `CLAUDE.md` with a task-to-skill routing table, `.claude/rules/`, and skills. The model can ignore these.
   - Local gates: hooks and permission rules in `.claude/settings.json`, executed by Claude Code rather than the model.
   - Merge gates: GitHub branch rules and required CI checks, which bind every actor.
6. **Harness protection.** `CODEOWNERS` covers `.claude/`, `CLAUDE.md`, and CI configuration. CI rejects changes that weaken a gate (lowered thresholds, new `#[allow]` or `#[ignore]`, deleted tests) without a recorded exception. The harness files are linted in CI.
7. **Human gates become repository state.** Approval steps are expressed as GitHub state such as a label, review, or merged pull request, never as a wait in chat.

## Consequences

- Every vendored skill needs a rewrite pass for Rust, GitHub Issues, and `docs/` paths before it is usable.
- All hooks, CI gates, and branch rules are authored here; upstream supplies none.
- Upstream improvements arrive only through a deliberate re-audit, done as a diff against the recorded commit.
- The harness does not rely on any contributor's personal Claude Code configuration.

## Open items

- The hook gates are designed in [ADR-0021](0021-gates-and-harness-build-order.md) from documented Claude Code primitives and are untested. Pin the Claude Code version and verify hook and frontmatter fields when the harness is built.
- `deprecation-and-migration` is finalized after the database decision.
