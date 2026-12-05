# ADR-0021: Gates and the order in which the harness is built

- **Status:** Accepted
- **Date:** 2026-12-06

## Context

[ADR-0001](0001-agent-harness.md) set three layers of enforcement: guidance, local gates, and merge gates. It left open how each gate is built, and how a rule that a person confirms a change before the full test suites run can work when agents run unattended. This record settles what each layer checks, how the owner's approval is expressed, and the order in which the harness is built.

The following was checked on 2026-12-05.

- **A Claude Code hook can block an action before it runs.** The documentation says: "Exit with code 2 to block the action". A hook that runs after a tool cannot block it, because "the tool already ran".
- **A hook that fails does not block by default.** A setting, `"onFailure": "block"`, changes that. A deny rule in the permission settings always wins over an allow rule.
- **`CLAUDE.md` is not enforced.** The documentation describes it as "context, not enforced configuration". It also advises: "Give Claude something it can run that comes back pass or fail."
- **An author cannot approve their own pull request.** GitHub's documentation states: "Pull request authors cannot approve their own pull requests."
- **A ruleset binds everyone who is not on its bypass list.** The list is explicit and can be empty.
- **Required checks.** uv's ruleset requires no review and one check, a job that passes only when every required job has passed. tokio requires about 45 checks by name. rustls requires one review, 13 checks, and a merge queue. ripgrep requires no checks. A merge queue needs an organization.
- **Delivery research.** DORA advises teams to "start by building a skeleton deployment pipeline", and reports that working in small batches counters the instability that AI-assisted development adds. Google's published practice runs only fast and reliable tests before a change is submitted.
- **Code review research.** A study at Microsoft (Bacchelli and Bird, 2013) found that review yields fewer defects than its participants expect, and more understanding of the change. Review alone is therefore not the defect gate; the automated checks are.
- **No study was found** on gate design for a repository written by agents. The published account from OpenAI describes few blocking gates, for teams with a high rate of change.

## Decision

### Local gates

1. **Local gates give fast feedback and are not the binding layer.** They run in seconds.
2. **Deny rules** in `.claude/settings.json` refuse a push to the default branch, a commit or push with `--no-verify`, and a write to `.claude/`, `CODEOWNERS`, or `.github/`.
3. **A hook before each commit** runs `cargo fmt --check` and `cargo check`, and blocks the commit when either fails or when the hook itself fails.
4. **A hook when the agent stops** runs clippy and the unit tests, and sends the agent back to work when either fails. It is guarded so that it does not repeat without end.

### Merge gates

5. **One ruleset protects the default branch, and its bypass list is empty.** It binds the owner as well.
6. **Every change arrives as a pull request.** The ruleset forbids a force push and a deletion of the branch, requires a linear history, and allows only a squash merge.
7. **One check is required.** It is a job that passes only when all of these pass: formatting, clippy, the full test suite, cargo-deny, the check that rejects a change which weakens a gate, and the lint of the harness files ([ADR-0020](0020-code-layout-and-rust-tools.md), ADR-0001).
8. **One approval is required, from the owner.** The approval must come after the last push, and the owner is the code owner of every file.
9. **Agents open pull requests under a separate GitHub identity** that can write to the repository and cannot administer it. The owner can then approve, which an author cannot do.

### The owner's confirmation

10. **The owner's approval of the pull request is the human gate.** It is repository state, as ADR-0001 requires.
11. **The full test suites run in CI, unattended, on every pull request.** They are not run locally during implementation.
12. **The owner tries the change from the pull request's branch before approving.** Tests and coverage for a confirmed change are added to the same pull request. Because an approval must follow the last push, the owner approves the hardened change, not an earlier state.
13. **A change that is sensitive for security, can lose data, or is hard to reverse is written test first.**

### Build order

14. **The merge gate is built and proven before any product code.**
    1. The repository, with the license ([ADR-0019](0019-license-and-repository.md)) and `CODEOWNERS`.
    2. An empty package with one test and the pinned compiler.
    3. CI with the one required job.
    4. The ruleset, proven with a pull request that fails the check and with an attempt by the author to approve it.
    5. The separate identity, proven with one pull request that the owner approves.
    6. A minimal `CLAUDE.md`, the deny rules, and the two hooks, each tried once.
    7. The vendored skills (ADR-0001), then the first sprint ([product requirements](../prd/product-requirements.md), section 8).
    8. Product code, in small pull requests.

## Alternatives considered

- **A label as the owner's approval.** An agent with write access can set a label.
- **Many required checks, each by name.** Every renamed or added job would need a change to the ruleset, which only the owner can make.
- **No required review, as in uv.** The owner's approval is the only point at which a person confirms that a change has real effect.
- **The full test suites in a local hook.** They are slow, and a local hook binds only an agent that runs under this project's settings. CI binds every actor.
- **A merge queue.** It needs an organization and solves a problem of many pull requests merging at once, which one owner does not have.
- **Signed commits.** They prove who made a commit. The ruleset already limits who can merge.
- **A separate pre-commit framework.** Claude Code's hooks cover the same checks with no added tool.
- **Agents working under the owner's own GitHub account.** The owner would be the author of every pull request and could approve none of them.

## Consequences

- Nothing reaches the default branch without the owner's approval, including the owner's own changes, which need a second identity to author or to approve.
- The owner creates the separate identity. An agent never creates an account.
- An agent cannot change the harness files under the project's settings.
- The check that passes locally is a subset of CI. A change can pass the hooks and fail the merge gate.
- A change to the ruleset is an action by the owner in GitHub's settings and is not reviewed in a pull request.

## Open items

- Whether a ruleset with an empty bypass list binds the owner of a repository in a personal account. To be tested in step 4. If it does not, the repository belongs in an organization.
- The form of the separate identity: a GitHub App or a second user account. To be tested in step 5.
- Whether the hooks and deny rules hold when Claude Code runs with permission prompts switched off. To be tested in step 6, with the Claude Code version pinned.
- How a planned change to the harness files is made, given the deny rules.
- The coverage level the required check enforces ([ADR-0020](0020-code-layout-and-rust-tools.md)).
