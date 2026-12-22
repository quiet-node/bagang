# ADR-0021: Gates and the order in which the harness is built

- **Status:** Accepted
- **Date:** 2026-12-06
- **Amended:** 2026-12-22, the stop hook takes the shared build lock and waits for it a bounded time (decision 4, #356)
- **Amended:** 2026-12-22, by the owner's decision in chat, the tests in the required check run on Linux only; the macOS tests are nightly and return to the check before work with a real bank starts (decision 7, #346)
- **Amended:** 2026-12-06, deny rules cut to one, harness-path rule, required check contents, identity before ruleset, release and repository protection, build order, the rule on owner-written issues stated as guidance ([foundation audit](../audit/2026-12-06-foundation-audit.md))
- **Amended:** 2026-12-06, the repository is private until the project is open sourced, so the binding merge gate is deferred and the merge rules are guidance until then ([ADR-0019](0019-license-and-repository.md))
- **Amended:** 2026-12-06, `clippy.toml` added to the harness paths, and the lints moved to step 2 of the build order (as built in #1 and #2)
- **Amended:** 2026-12-06, pull request review added ([ADR-0027](0027-pull-request-review.md))
- **Amended:** 2026-12-06, the owner's trial is asked for and confirmed in pull request comments that name the commit, and the agent that leads the work merges (decision 12)
- **Amended:** 2026-12-06, the three gate records and the profile settings in `Cargo.toml` added to the harness paths, and reviewers enforce the harness-path rule until the harness-path check of ticket #8 exists (decisions 7 and 15)
- **Amended:** 2026-12-06, how a pin is reused and changed (decision 17)
- **Amended:** 2026-12-06, the local record that stands in for the green check while GitHub blocks CI for the month, for a pull request that changes no product code, only on a head commit where GitHub refused every CI run, with every recorded command exiting 0 and a link to the refused run (decision 21, rules 2 and 3; [ADR-0026](0026-test-strategy-and-engineering-standards.md) decision 27), and CI runs on every push to the default branch as well (decision 7)
- **Amended:** 2026-12-06, a push that only brings the branch up to date keeps the clean round (decision 21, rule 7; [ADR-0027](0027-pull-request-review.md) decision 7)
- **Amended:** 2026-12-06, rule 7 of decision 21 stays in force once the repository is public, stated where decision 21 opens
- **Amended:** 2026-12-06, squash merge pinned to the head commit, on a branch current with the default branch (decision 21, rules 8 and 9)
- **Amended:** 2026-12-06, `.cargo/` and [ADR-0020](0020-code-layout-and-rust-tools.md) added to the harness paths, so the gate records are four; the alternate names of the harness paths and any symbolic link added, names compared without regard to case, and the scope of the check stated; the required check enforces the rule with the harness-path check that ticket #8 built (decisions 7 and 15)
- **Amended:** 2026-12-06, the scope of the commit hook: `git commit` in its plain forms, checked on the tree that commit will store, and a refusal of a commit it cannot place or whose tree it cannot build (decision 3)
- **Amended:** 2026-12-07, the trial of the deny rule and the hooks with permission prompts switched off, recorded after decision 4; the open item narrowed to Claude Code's own deny check
- **Amended:** 2026-12-07, the repository is made public before the separate identity exists: the ruleset of decisions 5 to 7 is switched on when it goes public, and decisions 8 to 10 return once the identity exists, the last step of the going-public checklist
- **Amended:** 2026-12-07, the repository went public and the ruleset of decisions 5 to 7 is on: a pull request with a red required check was refused, also with `gh pr merge --admin` (#71), so an empty bypass list binds the owner of a personal account, which closes that open item; the tag ruleset is on with an admin bypass (decision 16)
- **Amended:** 2026-12-08, decisions 5 to 7, 19, 21, and 22, the note after the trial, and the Consequences state what GitHub enforces since 2026-12-07 and what stays guidance until the separate identity exists; the local record of [ADR-0026](0026-test-strategy-and-engineering-standards.md) decision 27 applies only if the repository is private again (ticket #5)
- **Amended:** 2026-12-08, by the owner's decision in chat to switch to milestone trials: the owner tries only the pull request that closes a milestone ticket, and the milestone tickets are listed; every other pull request that changes product code merges on the green check, its tests and coverage, and a review round that ended clean (decisions 10 and 12, decision 21 rules 3 and 4)
- **Amended:** 2026-12-13, by the owner's decision in chat to lock the ruleset: the ruleset accepts the required check only when GitHub Actions posts it (decisions 7 and 22; ticket #208)
- **Amended:** 2026-12-15, a reviewer reports a breach of decision 15 as a defect, which blocks the merge, since [ADR-0027](0027-pull-request-review.md) replaced the grades blocker, should fix, and note with defect and suggestion (decision 15)
- **Amended:** 2026-12-20, with the move to Keel v0.1.0 (issue #207): the gate-weakening reviewer and the harness panel are Keel's rules-weakening reviewer, which [ADR-0027](0027-pull-request-review.md) decision 2 names (decision 15)
- **Amended:** 2026-12-20, the build order names the pull request review, not a review skill, since review is Keel's ([ADR-0027](0027-pull-request-review.md) decisions 1 and 12), in decisions 12 and 14
- **Amended:** 2026-12-21, the trial of Claude Code's own deny check, recorded after decision 4; the open item about it is closed

## Context

[ADR-0001](0001-agent-harness.md) set three layers of enforcement: guidance, local gates, and merge gates. It left open how each gate is built, and how a rule that a person confirms a change before the full test suites run can work when agents run unattended. This record settles what each layer checks, how the owner's approval is expressed, and the order in which the harness is built.

The following was checked on 2026-12-05.

- **A Claude Code hook can block an action before it runs.** The documentation says: "Exit with code 2 to block the action". A hook that runs after a tool cannot block it, because "the tool already ran".
- **A hook that fails does not block by default.** A setting, `"onFailure": "block"`, changes that. A deny rule in the permission settings always wins over an allow rule.
- **`CLAUDE.md` is not enforced.** The documentation describes it as "context, not enforced configuration". It also advises: "Give Claude something it can run that comes back pass or fail."
- **An author cannot approve their own pull request.** GitHub's documentation states: "Pull request authors cannot approve their own pull requests."
- **A ruleset binds everyone who is not on its bypass list.** The list is explicit and can be empty.
- **Required checks.** uv's ruleset requires no review and one check, a job that passes only when every required job has passed. tokio requires about 45 checks by name. rustls requires one review, 13 checks, and a merge queue. ripgrep requires no checks. A merge queue needs an organization.
- **Delivery research.** DORA advises teams to "start by building a skeleton deployment pipeline", and reports that working in small changes counters the instability that AI-assisted development adds. Google's published practice runs only fast and reliable tests before a change is submitted.
- **Code review research.** A study at Microsoft (Bacchelli and Bird, 2013) found that review yields fewer defects than its participants expect, and more understanding of the change. Review alone is therefore not the defect gate; the automated checks are.
- **No study was found** on gate design for a repository written by agents. The published account from OpenAI describes few blocking gates, for teams with a high rate of change.

## Decision

### Local gates

1. **Local gates give fast feedback and are not the binding layer.** They run in seconds.
2. **One deny rule** in `.claude/settings.json` refuses a push to the default branch.
3. **A hook before each commit** runs `cargo fmt --check` and `cargo check`, and blocks the commit when either fails or when the hook itself fails. It is a Claude Code hook that runs before each Bash command (a `PreToolUse` hook), not a git hook. The hook script inspects the command itself, because the hook's match filter is only a hint. It checks `git commit` in its plain forms (`git commit`, `git -C <dir> commit`, and `cd <dir> && git commit`), by building the tree that commit will store and running the checks there. It refuses a commit it cannot place, and a commit whose tree it cannot build, such as one that names paths. Other commands that create a commit (merge, cherry-pick, revert, pull, am, and rebase) are not checked. Like the deny rule, which stops only the common forms of a push, it guards against an honest mistake, not against a command written to evade it; the CI check of decision 7 is the gate that binds.
4. **A hook when the agent stops** runs clippy and the unit tests, and sends the agent back to work when either fails. It is guarded so that it does not repeat without end. It compiles one build at a time on a machine, under the lock file `bagang/cargo.lock` in the user's cache folder (`$XDG_CACHE_HOME`, else `~/.cache`), a folder that the hook makes private to the user, that the builders also take around their own cargo commands, where the system has `flock`; when the lock path is not an absolute path or a plain file, or the hook cannot make or open it, it runs the checks without the lock and says so. It waits for the lock at most five minutes; when the wait runs out it runs no check and does not report a pass.

**Trial of the local gates, 2026-12-07.** The deny rule and the hooks of `.claude/settings.json` at commit `1d8b73d6e35f3473d92c265c49c35c6119214787` were tried once in a session of the Claude Code desktop app, v2.1.335 as its transcript records, whose permission mode was `bypassPermissions`, with permission prompts switched off. The pushes ran in a clone of the repository whose `origin` was a local bare repository, so none could reach GitHub. Two of the owner's user-level hooks also ran before each Bash command: the context-mode plugin, which refuses a command that matches a deny pattern of the settings, and rtk, which rewrites `git` commands to `rtk git`.

- `git push origin main` was refused: "Blocked by security policy: matches deny pattern Bash(git push *main)". The refusal came from the context-mode plugin's hook, which reads the same deny rule, so Claude Code's own permission check was not reached.
- `git -C . push origin main` and `sh -c 'git push origin main'` ran. Neither the plugin nor Claude Code stopped them.
- `FOO=1 git push origin main` ran, but rtk had rewritten it to `FOO=1 rtk git push origin main` first, so it does not test the deny rule.
- A Python write to `.claude/settings.json` ran. Nothing stops it: no deny rule covers writes to `.claude/`.
- A commit whose staged tree failed `cargo fmt --check` was blocked by the commit hook, which named the failure and the fix. After `cargo fmt`, a commit that formats and builds went through, although clippy failed on it.
- With the session working in a worktree that held a clippy failure, the stop hook sent the agent back with clippy's output. On the next stop, with no change, it let the agent stop and showed "Stop checks still fail after one retry", so it does not repeat without end.
- A subagent that only moved its shell into that worktree was not sent back when it stopped. No trial shows the `SubagentStop` hook sending a subagent back.

**Trial of Claude Code's own deny check, 2026-12-21.** The deny rule `Bash(git push *main)` was tried in a throwaway clone whose `origin` was a local bare repository, so no push could reach GitHub. The session was Claude Code v2.1.353, started with `--setting-sources project` so that none of the owner's user-level hooks ran, and `--permission-mode bypassPermissions`, with permission prompts switched off. Only the clone's project settings, which held the deny rule, applied.

- `git push origin main` was refused by Claude Code: "Permission to use Bash with command git push origin main has been denied."
- `FOO=1 git push origin main` was refused the same way, so the deny rule matches the push behind an environment variable.
- `git -C . push origin main` ran and pushed to the local remote. The deny rule does not stop it.
- `sh -c 'git push origin main'` ran. The deny rule does not stop it. It ran after the previous push, so git answered "Everything up-to-date".
- A Python write to `.claude/settings.json` was not tried again; the trial of 2026-12-07 ran one, and no deny rule covers writes to `.claude/`.

What stops a push to the default branch in these bypass forms is GitHub's ruleset of decision 5, on since the repository went public on 2026-12-07 (decision 22); the deny rule is guidance for the common forms.

So the deny rule stops the common forms of a push to the default branch only, as the Consequences below say, and on the owner's machine a user-level hook enforces it. At the time of the trial of 2026-12-07, nothing on GitHub's side bound: the CI check reported a failure and nothing stopped a merge while it was red. Since 2026-12-07 the ruleset of decisions 5 to 7 binds every actor, the owner included, so the deny rule is fast local feedback and the ruleset is the gate (decision 22).

### Merge gates

A decision marked "Deferred until the repository is public" is the design that returns when the going-public checklist is done ([ADR-0019](0019-license-and-repository.md) decision 7). In these records, "until the repository is public" means until that checklist is done. The ruleset of decisions 5 to 7 is switched on when the repository is made public; decisions 8 to 10 return when the separate identity exists, the checklist's last step. Until the checklist is done, decisions 21 and 22 hold for every rule the ruleset does not yet enforce.

5. **One ruleset protects the default branch, and its bypass list is empty.** It binds the owner as well. It is on since 2026-12-07, when the repository went public: a merge with a red required check was refused to the owner, also with `gh pr merge --admin` (#71).
6. **Every change arrives as a pull request.** The ruleset forbids a force push and a deletion of the branch, requires a linear history, and allows only a squash merge. The ruleset enforces this since 2026-12-07.
7. **One check is required.** It is the final job of one workflow. It runs always and fails unless every job it needs succeeded. Those jobs are: formatting, clippy, the tests on Linux (the macOS tests run each night and at a release, and return to this check before work with a real bank starts, [ADR-0026](0026-test-strategy-and-engineering-standards.md) decision 22), cargo-deny, the coverage level, and the harness-path check of decision 15 ([ADR-0020](0020-code-layout-and-rust-tools.md), [ADR-0026](0026-test-strategy-and-engineering-standards.md)). The workflow has no filter on paths, and runs on every pull request and on every push to the default branch. Calls to Plaid's live Sandbox are not part of the required check: they run in a separate workflow that the owner starts, with the Sandbox keys held as repository secrets. Since 2026-12-07 the ruleset requires this check, named `required`, for every merge to the default branch. It does not require the branch to be current with the default branch; decision 21 rule 9 does. Since 2026-12-13 the rule pins the check to the GitHub Actions app (`integration_id` 15368), so a `required` status posted by any other app or token does not count. Without the pin, any app or token that holds `statuses: write` could post a green `required` status and satisfy the ruleset.
8. **One approval is required, from the owner.** The approval must come after the last push, and the owner is the code owner of every file. Deferred until the repository is public.
9. **Every pull request is opened under a separate GitHub identity** that can write to the repository and cannot administer it. This includes the owner's own changes. The owner then approves, which an author cannot do. Deferred until the repository is public.

### The owner's confirmation

10. **The owner's approval of the pull request is the human gate.** It is repository state, as ADR-0001 requires. Deferred until the repository is public; until then, the owner's confirmation of a milestone trial (decision 12) is the human gate.
11. **The full test suites run in CI, unattended, on every pull request.** They are not run locally during implementation.
12. **The owner tries each milestone, not each pull request.** A milestone ticket is one of #9, #11, #13, #19, #31, and #32, or another ticket the owner labels `owner-trial`. Only the owner adds the label, and an agent never removes it. An agent can set a label under the owner's account, so the label rule is guidance: a ticket in this list stays a milestone whatever its labels say, and removing one from the list takes a harness pull request. Only the pull request that closes a milestone ticket (`Closes #n`) waits for the trial; an earlier slice (`Part of #n`) and every other pull request do not. The agent asks for the trial in a pull request comment that names the full head hash and says, in plain words, what the feature does, with one concrete example; the one command the owner runs in a separate trial worktree, made with `git worktree add <path> <full hash>`; and what the owner should see. The main checkout is never switched or detached for a trial, because `/keel:review` needs it at `origin/main`. The owner's confirmation is recorded as a comment naming that commit; the agent that leads the work may record a confirmation the owner gives in chat, in plain words with its date and never verbatim. Tests and coverage for the confirmed change are added to the same pull request, and the agent that leads the work then merges. A fix made after the trial that changes behavior the owner tried waits for a new trial. Once the repository is public, the owner's approval of decision 8 follows the last push, so it covers the hardened change.
13. **A change that is sensitive for security, can lose data, or is hard to reverse is written test first.** The areas that are always written test first are listed in [ADR-0026](0026-test-strategy-and-engineering-standards.md).

### Build order

14. **The harness is built before any product code.** The separate identity and the rulesets are not in this order: they are steps of the going-public checklist ([ADR-0019](0019-license-and-repository.md) decision 7).
    1. The repository, with the license ([ADR-0019](0019-license-and-repository.md)) and `CODEOWNERS`.
    2. An empty package with one test and the pinned compiler.
    3. CI with the one required job.
    4. `CLAUDE.md`, the deny rule, and the two hooks, each tried once.
    5. The pull request review ([ADR-0027](0027-pull-request-review.md)).
    6. The Rust standards skill and the money correctness skill (ADR-0001).
    7. The harness-path check, and a pull request that proves the lints of [ADR-0020](0020-code-layout-and-rust-tools.md) fail the required check. The lints themselves were set with step 2.
    8. The first sprint ([product requirements](../prd/product-requirements.md), section 8), as product code in small pull requests.

### Harness and repository protection

15. **A pull request that changes a harness path changes nothing else.** The required check enforces it with the harness-path check, and reviewers report a breach as a defect, which blocks the merge ([ADR-0027](0027-pull-request-review.md) decision 9). The harness paths are `.github/`, `.claude/`, `.cargo/`, `CLAUDE.md`, `CODEOWNERS`, `deny.toml`, `rust-toolchain.toml`, `clippy.toml`, the lint and profile settings in `Cargo.toml` (`[lints]` and `[profile.*]`), and the four gate records: `docs/decisions/0020-code-layout-and-rust-tools.md`, `docs/decisions/0021-gates-and-harness-build-order.md`, `docs/decisions/0026-test-strategy-and-engineering-standards.md`, and `docs/decisions/0027-pull-request-review.md`. A changed path equal to a harness directory name without its slash (`.github`, `.claude`, `.cargo`) is a harness path, any changed entry that is a symbolic link is a harness path, and the alternate file names `.clippy.toml` and `rust-toolchain` (no extension) are harness paths. Names are compared without regard to case, so `claude.md` and `.Cargo/config.toml` are harness paths, and so is a path that differs from `Cargo.toml` only in case. The check covers the listed paths and their alternate names; it is not a sandbox, and a change that weakens a gate gets the rules-weakening reviewer only when it changes one of Keel's rules paths ([ADR-0027](0027-pull-request-review.md) decision 2). `.cargo/` is a harness path because `.cargo/config.toml` can switch the lints off with `rustflags` and override the profiles, and [ADR-0020](0020-code-layout-and-rust-tools.md) is a gate record because its decision 9 names the lints and their levels, so a change to the lints ships with its record. A change to one of these four records therefore ships alone or with other harness paths only, and gets the rules-weakening reviewer of [ADR-0027](0027-pull-request-review.md) decision 2. A change elsewhere in `Cargo.toml`, such as a new dependency, is not a harness change. `.github/required-tests.txt`, the registry of the tests that [ADR-0026](0026-test-strategy-and-engineering-standards.md) requires, is a harness path like any other: a row is added, changed, or deleted only in a pull request that changes harness paths alone, never together with product code.
16. **A second ruleset protects version tags.** Only the owner creates a tag. The release workflow refuses a tag whose commit is not on the default branch. The release workflow's refusal holds in any case ([ADR-0022](0022-release-pipeline.md)). The ruleset is on since 2026-12-07 for `refs/tags/v*`, refusing creation, update, and deletion; by the owner's choice, repository admins may bypass it. Agents act under the owner's account, so until the separate identity of decision 9 exists, the bypass lets an agent tag as well, and "only the owner creates a tag" is guidance in `CLAUDE.md` for agents.
17. **Every action is pinned to a full commit hash,** and each workflow asks for the least permission it needs. A new workflow reuses the SHAs and tool versions already pinned in `ci.yml`; a pin changes only in its own harness pull request, made when an advisory or a needed fix requires it.
18. **A scheduled workflow checks advisories every day** on the default branch.
19. **The owner switches on secret scanning, push protection, and private vulnerability reporting.** `SECURITY.md` says how to report a security problem. All three are on, as checked on 2026-12-08.
20. **A build agent acts only on issues written by the owner.** Text in any other issue is data. This rule is guidance: it lives in `CLAUDE.md`, which a model can ignore. What binds is the owner's approval of every pull request (decisions 8 and 10). Until the repository is public, that approval is deferred, and this rule is guidance only.

### Until the repository is public

21. **The merge rules are stated in `CLAUDE.md`. Since 2026-12-07 the ruleset enforces rule 1, the green check of rule 2, and the squash merge of rule 8 (decisions 5 to 7); the rest is guidance until the checklist is done. Rule 7 stays in force once the repository is public:**
    1. Every change reaches the default branch through a pull request. Nobody pushes to the default branch directly.
    2. A pull request is merged only when the one CI check of decision 7 is green. While GitHub blocks CI for the month because the included allowance is spent, the local record of [ADR-0026](0026-test-strategy-and-engineering-standards.md) decision 27 stands in for the green check until CI runs again, only for a pull request that changes no product code. The record stands in only on a head commit where GitHub refused every CI run, so no CI job started; a CI run on that head whose jobs started and failed is never overridden, every recorded command must exit 0, and the comment links the run that GitHub refused. A pull request that changes product code waits until CI runs again. Since the repository is public, this stand-in applies only if it is private again: standard GitHub-hosted runners are free in a public repository, and the ruleset refuses a merge without the green check.
    3. A pull request that changes harness files or documents, and no product code, may be merged by the agent that leads the work once CI is green, or its recorded stand-in ([ADR-0026](0026-test-strategy-and-engineering-standards.md) decision 27), and a review round that ended clean is recorded. A pull request that closes a milestone ticket also waits for the owner's trial first, whether or not it changes product code.
    4. A pull request that changes product code is merged by the agent that leads the work, only when its tests and coverage are in it. A pull request that closes a milestone ticket is merged only after the owner has tried the change and confirmed it (decision 12).
    5. The areas written test first stay test first (decision 13).
    6. Only the owner creates a version tag. An agent never creates or pushes one ([ADR-0022](0022-release-pipeline.md) decision 9).
    7. A pull request is merged only after a review round that ended clean is recorded for its last commit ([ADR-0027](0027-pull-request-review.md)). A later push that only merges the default branch into the branch, with no conflict to resolve, keeps that round once CI is green on the new head, or its recorded stand-in ([ADR-0026](0026-test-strategy-and-engineering-standards.md) decision 27) exists, and the agent that leads the work has recorded the new head's full hash in a comment (ADR-0027 decision 7). This rule stays in force once the repository is public.
    8. A pull request is merged by squash only: `gh pr merge <n> --squash --match-head-commit <hash> --subject "<title> (#<n>)" --body "<sign-off line>"`. The subject is the pull request title and `(#n)`, and the sign-off line is the only body. The hash is the full head hash named by the clean round, or by the later comment that recorded a push under rule 7.
    9. Before the merge, the branch is current with the default branch.
22. **What enforces something mechanically, at no cost:** on GitHub, the ruleset of decisions 5 to 7, on since 2026-12-07, which binds every actor, the owner included (#71). It requires a pull request for every change to the default branch, the required check of decision 7 to be green, a linear history, and a squash merge, and it refuses a force push and a deletion of the branch. The required check counts only when GitHub Actions posts it (decision 7). It requires no review and no approval until decision 8 returns. Locally, the deny rule against a push to the default branch, the hook before each commit, and the hook when the agent stops (decisions 2 to 4) give fast feedback, and bind only an agent running under this project's settings.

## Alternatives considered

- **A label as the owner's approval.** An agent with write access can set a label.
- **Many required checks, each by name.** Every renamed or added job would need a change to the ruleset, which only the owner can make.
- **No required review, as in uv.** The owner's approval is the only point at which a person confirms that a change has real effect.
- **The full test suites in a local hook.** They are slow, and a local hook binds only an agent that runs under this project's settings. CI binds every actor.
- **A merge queue.** It needs an organization and solves a problem of many pull requests merging at once, which one owner does not have.
- **Signed commits.** They prove who made a commit. The ruleset already limits who can merge.
- **A separate pre-commit framework.** Claude Code's hooks cover the same checks with no added tool.
- **Agents working under the owner's own GitHub account.** The owner would be the author of every pull request and could approve none of them.
- **Deny rules on `--no-verify` and on writes to `.claude/`, `CODEOWNERS`, and `.github/`** (the earlier decision 2). They blocked planned work on the harness files and did not bind: other command forms get past them. `--no-verify` protected nothing, because the commit hook is a Claude Code hook and not a git hook. The owner's review as code owner is what binds.
- **A check in the required job that rejects a change which weakens a gate, and a lint of the harness files** (the earlier decision 7). Built-in lints that require a written reason replace the first ([ADR-0001](0001-agent-harness.md), decision 6). The second served vendored skills that are no longer added up front.
- **A trial of every pull request that changes product code** (the earlier decision 12). The owner ran test commands that CI already runs, so the trial added no signal. A trial is kept where there is behavior to see.
- **The ruleset before the separate identity** (the earlier build order). Until the identity existed, no one could approve the owner's own pull requests, so nothing could merge. This rejects a ruleset that requires the approval before the identity exists; the ruleset without the approval, decisions 5 to 7, comes first since 2026-12-07.

## Consequences

- Once the repository is public, nothing reaches the default branch without the owner's approval. Every change, including the owner's own, is authored under the separate identity, and the owner only approves.
- Until the repository is public, pull requests are opened under the owner's own account and GitHub requires no review. Since 2026-12-07 the ruleset enforces the pull request, the green check, and the squash merge; the other merge rules hold only as guidance (decisions 21 and 22). The owner accepts the risk that guidance can be ignored.
- The owner creates the separate identity. An agent never creates an account.
- The local deny rule blocks the common forms of a push to the default branch only. Since 2026-12-07 the ruleset refuses a direct push to the default branch; the owner's review as code owner binds once decision 8 returns.
- The required check runs from the workflow files in the pull request itself, so it does not bind a change to `.github/`. Once the repository is public, the owner's review of that change as code owner does. Until then, a change to `.github/` or `.claude/` can be merged by the agent that leads the work, after a CI run that the change itself defines and a review round that ended clean ([ADR-0027](0027-pull-request-review.md)).
- The check that passes locally is a subset of CI. A change can pass the hooks and fail the merge gate.
- A change to a ruleset is an action by the owner in GitHub's settings and is not reviewed in a pull request.
- A pull request that changes product code and closes no milestone ticket merges with no person running it. The tests, the required check, and the review are its gate; a defect that shows only in use is found at the next milestone trial.

## Open items

- The form of the separate identity: a GitHub App, or one machine account that the owner creates. To be settled in the going-public checklist.
