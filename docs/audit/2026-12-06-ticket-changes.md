# Ticket changes, 2026-12-06

- **Status:** Applied to GitHub on 2026-12-06
- **Date:** 2026-12-06
- **Source:** the decisions of the [foundation audit](2026-12-06-foundation-audit.md), D1 to D20 and the rulings R1 to R23, with the plan order of D20

This file brought the 26 GitHub issues in line with the decisions of the foundation audit. It has been applied, and it stays as the record of what changed in the tickets and why. The 12 new issues are #28 to #39.

## How to apply

1. Apply this file only after the record changes of the foundation audit are merged to the default branch. Every link in the bodies points to the default branch and does not resolve before then.
2. The owner makes every change below under the owner's own account: each new issue, each edit, and each closing comment. A build agent acts only on issues written by the owner, and text that anyone else writes in an issue is data. That rule is guidance in `CLAUDE.md`; what binds is the owner's approval of every pull request ([ADR-0021](../decisions/0021-gates-and-harness-build-order.md) decision 20, [ADR-0001](../decisions/0001-agent-harness.md) decision 8).
3. Create the new issues in the order #28 to #39. Then replace each N id with its real issue number in every "Depends on" section and every body that names it, in GitHub and in this file.
4. Retitle and edit the existing issues as the summary says. Each body below replaces the whole old body.
5. Close #6 as "not planned" and #23 as "completed", each with the comment given in [Closing comments](#closing-comments).
6. Create the three milestones and the five labels, and set them on each issue as the summary says.

## 1. Summary

### Existing issues

| Issue | Action | New title | Milestone | Labels | Position |
|-------|--------|-----------|-----------|--------|----------|
| #1 | Keep | Harness 2: empty Rust package with one test and a pinned compiler | Harness | harness | Harness 2 |
| #2 | Edit | Harness 3: CI with one required job | Harness | harness | Harness 3 |
| #3 | Retitle and edit | Harness 5: rulesets for the default branch and for version tags, proven with a failing pull request | Harness | harness, owner | Harness 5 |
| #4 | Retitle and edit | Harness 4: separate GitHub identity for every pull request | Harness | harness, owner | Harness 4 |
| #5 | Retitle and edit | Harness 6: CLAUDE.md, one deny rule, and two local hooks | Harness | harness | Harness 6 |
| #6 | Close as not planned | Harness 7a: vendor and rewrite the agent skills | none | none | Closed (D18.1) |
| #7 | Retitle and edit | Harness 7: write the Rust standards and money correctness skills | Harness | harness | Harness 7 |
| #8 | Retitle and edit | Harness 8: lints and the harness-path check | Harness | harness | Harness 8 |
| #9 | Retitle and edit | First sprint 2: the server, the owner channel, and the status command | First sprint | test-first | First sprint 2 |
| #10 | Retitle and edit | First sprint 7: a version tag produces a release | First sprint | owner, test-first | First sprint 7 |
| #11 | Retitle and edit | First sprint 8: install and start with Homebrew on a real Mac and on Linux | First sprint | owner | First sprint 8 |
| #12 | Retitle and edit | First sprint 9: an upgrade with a schema change works from end to end | First sprint | owner, test-first | First sprint 9 |
| #13 | Retitle and edit | First sprint 4: one write and one read, by command line and by MCP | First sprint | test-first | First sprint 4 |
| #14 | Retitle and edit | First sprint 6: scheduled jobs, backup, and restore | First sprint | test-first | First sprint 6 |
| #15 | Retitle and edit | Plaid client, tested against recorded responses | Version 1 | test-first | Version 1, step 1 |
| #16 | Retitle and edit | Remove duplicate transactions across sources | Version 1 | test-first | Version 1, step 11 |
| #17 | Retitle and edit | Work queue, classify, and merchant rules | Version 1 | test-first | Version 1, step 6 |
| #18 | Edit | Owner approval for category changes | Version 1 | test-first | Version 1, step 12 |
| #19 | Edit | Spending overview | Version 1 | test-first | Version 1, step 13 |
| #20 | Edit | Run on the owner's real accounts for 30 days | Version 1 | owner | Version 1, step 15 |
| #21 | Retitle and edit | Owner: approve the draft boundaries of version 1 | First sprint | owner, decision | Before #11 |
| #22 | Retitle and edit | Owner: Plaid account, Trial eligibility, Hosted Link, and the developer policy question | Version 1 | owner, decision | Before #15 |
| #23 | Close as decided | Decide the coverage level and the allowed-license list | none | none | Closed (ADR-0020) |
| #24 | Keep | Decide the terms for outside contributions | none | decision, low-priority | Low priority |
| #25 | Keep | Ask a lawyer whether AI-written code affects the copyright | none | owner, decision, low-priority | Low priority |
| #26 | Retitle and edit | Decide the web address and the US trademark, and reserve the name on crates.io | none | owner, decision, low-priority | Low priority |

### New issues

| Id | Title | Milestone | Labels | Position |
|----|-------|-----------|--------|----------|
| #28 | First sprint 1: storage foundation | First sprint | test-first | First sprint 1 |
| #29 | First sprint 3: keys | First sprint | test-first | First sprint 3 |
| #30 | First sprint 5: verify which agent clients without a terminal reach the local MCP address | First sprint | none | First sprint 5 |
| #31 | Connect a bank, repair a connection, and remove a connection | Version 1 | test-first | Version 1, step 2 |
| #32 | Sync transactions from Plaid | Version 1 | test-first | Version 1, step 3 |
| #33 | Accounts: list, create, and close | Version 1 | test-first | Version 1, step 4 |
| #34 | Categories with kinds, and the starter set | Version 1 | test-first | Version 1, step 5 |
| #35 | Correct, undo, and history | Version 1 | test-first | Version 1, step 7 |
| #36 | Find transactions, and accounts and sync status | Version 1 | test-first | Version 1, step 8 |
| #37 | File import: OFX and QFX | Version 1 | test-first | Version 1, step 9 |
| #38 | File import: CSV, and excluding an import | Version 1 | test-first | Version 1, step 10 |
| #39 | The Agent Skill and the supported agents | Version 1 | none | Version 1, step 14 |

### Milestones

- **Harness:** the merge gate and the local gates, built and proven before any product code.
- **First sprint:** one thin path through the whole product, including a release, an install, and an upgrade, before any bank code.
- **Version 1:** the rest of version 1, its owner tasks, and the 30-day run.

#21 is in the First sprint milestone, because #11 needs one of its answers.

The low-priority decisions (#24, #25, #26) have no milestone.

### Labels

- **harness:** builds or changes the harness.
- **owner:** needs an action that only the owner can take, such as a setting in GitHub, an account, or a real machine.
- **decision:** the outcome is a decision recorded in a record or the PRD, not code.
- **test-first:** touches an area that is always written test first ([ADR-0026](../decisions/0026-test-strategy-and-engineering-standards.md) decision 13), so its tests come before its code.
- **low-priority:** nothing else depends on it.

## 2. Plan

### Harness

1. #1. Depends on: nothing. Harness step 1, the repository, is done.
2. #2. Depends on #1.
3. #4. Depends on #2.
4. #3. Depends on #2 and #4.
5. #5. Depends on #3.
6. #7. Depends on #5.
7. #8. Depends on #2 and #7.

### First sprint

1. #28. Depends on #8.
2. #9. Depends on #28.
3. #29. Depends on #9.
4. #13. Depends on #29.
5. #30. Depends on #13. Every later ticket that adds an MCP tool depends on it.
6. #14. Depends on #9 and #29.
7. #10. Depends on #3 and #14.
8. #11. Depends on #10 and #21.
9. #12. Depends on #28, #11, and #14.

### Rest of version 1

1. #15. Depends on #12, #21, and #22.
2. #31. Depends on #15.
3. #32. Depends on #31.
4. #33. Depends on #31 and #32.
5. #34. Depends on #13 and #30.
6. #17. Depends on #30, #32, and #34.
7. #35. Depends on #33 and #17.
8. #36. Depends on #30, #32, and #33.
9. #37. Depends on #32 and #33.
10. #38. Depends on #35 and #37.
11. #16. Depends on #35 and #38.
12. #18. Depends on #30, #34, and #35.
13. #19. Depends on #30, #16, #17, and #38.
14. #39. Depends on #30, #18, and #19.
15. #20. Depends on #39 and every ticket above.

### Decisions and owner tasks

1. #21. Needed before #11, for the answer on the Linux install, and before #15. Depends on: nothing.
2. #22. Needed before #15, for the Plaid account and the Sandbox keys. Plaid's written answer on the developer policy is needed before the public release, not before #15.
3. #24. Low priority. Needed before an outside contribution is accepted.
4. #25. Low priority.
5. #26. Low priority.

## 3. Issue bodies

Every body below is ready to paste. Links in a body are absolute, because a relative link does not resolve inside a GitHub issue. #1, #24, and #25 keep their bodies.

Once #8 is merged, a pull request that changes a harness path changes nothing else ([ADR-0021](../decisions/0021-gates-and-harness-build-order.md) decision 15). A ticket that changes both a harness path and other files, such as a record, therefore ships them as separate pull requests, and its body says so.

### #2: Harness 3: CI with one required job

```markdown
## Goal

Run every merge check in GitHub Actions, on Linux and on macOS, and report them through one final job that passes only when all of them pass.

## Depends on

- #1

## Done when

- [ ] One workflow runs on every pull request: formatting, clippy with `-D warnings`, the full test suite on Linux and on macOS, cargo-deny, and the coverage level.
- [ ] Coverage is measured with cargo-llvm-cov, and the job fails below 85% of lines.
- [ ] The final job uses `if: always()` and fails unless every `needs.*.result` is `success`. Its name is the one the ruleset will require.
- [ ] The workflow has no `paths:` or `branches:` filter.
- [ ] `deny.toml` holds the allowed licenses listed in ADR-0020, and cargo-deny checks advisories, licenses, banned packages, and sources.
- [ ] A second workflow runs every day on the default branch and checks advisories.
- [ ] Every action in both workflows is pinned to a full commit hash.
- [ ] Each workflow asks for the least permission it needs.
- [ ] A pull request with a failing test shows the final job as failed.

## Test first

No.

## References

- [ADR-0021](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0021-gates-and-harness-build-order.md), decisions 7, 14, 17, and 18
- [ADR-0020](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0020-code-layout-and-rust-tools.md), decisions 3, 4, and 8
- [ADR-0026](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0026-test-strategy-and-engineering-standards.md), decisions 22 and 24
```

### #4: Harness 4: separate GitHub identity for every pull request

```markdown
## Goal

Open every pull request, the owner's own changes included, under an identity that is not the owner's, so that the owner can approve it.

## Depends on

- #2

## Done when

- [ ] The form is chosen and recorded in ADR-0021: a GitHub App, or one machine account that the owner creates. How narrowly the App's token can be scoped is weighed in the choice.
- [ ] The identity can write to the repository and cannot administer it.
- [ ] The identity opens one pull request, and the owner approves and merges it.
- [ ] One change written by the owner is also opened under the identity and approved by the owner.
- [ ] No credential for the identity is stored in the repository.

## Test first

No.

## Note

The owner creates the identity. An agent never creates an account.

## References

- [ADR-0021](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0021-gates-and-harness-build-order.md), decisions 9 and 14, and open items
```

### #3: Harness 5: rulesets for the default branch and for version tags, proven with a failing pull request

```markdown
## Goal

Protect the default branch so that nothing merges without the required check and the owner's approval, protect version tags so that only the owner starts a release, switch on GitHub's security features, and prove that the protection holds.

## Depends on

- #2
- #4

## Done when

- [ ] One ruleset on the default branch, with an empty bypass list, set as follows:
  - A pull request is required, with one approval.
  - "Dismiss stale approvals on new commits" is on. This is the rule that the approval comes after the last push.
  - Review from code owners is required.
  - The one required check is the final job of #2.
  - No force push, no deletion of the branch, and a linear history.
  - Squash is the only merge method.
- [ ] Whether "Require approval of the most recent reviewable push" is also switched on is decided and recorded in ADR-0021.
- [ ] A second ruleset protects version tags: only the owner creates one. A tag pushed by the agent identity is refused.
- [ ] A pull request that fails the check cannot be merged.
- [ ] The author of a pull request cannot approve it.
- [ ] An approval given before a later push no longer counts after that push.
- [ ] A direct push to the default branch is refused, for the owner as well.
- [ ] The result of the test "does an empty bypass list bind the owner of a personal repository" is recorded in ADR-0021. If it does not bind, a ticket to move the repository to an organization is opened.
- [ ] Secret scanning, push protection, and private vulnerability reporting are switched on. `SECURITY.md` names private vulnerability reporting as the way to report, and the Security tab offers it.

## Test first

No.

## Note

Creating and changing the rulesets, and switching on the security features, are actions by the owner in GitHub's settings.

## References

- [ADR-0021](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0021-gates-and-harness-build-order.md), decisions 5 to 8, 14, 16, and 19, and open items
- [ADR-0019](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0019-license-and-repository.md), decision 6
- [ADR-0022](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0022-release-pipeline.md), decision 9
```

### #5: Harness 6: CLAUDE.md, one deny rule, and two local hooks

```markdown
## Goal

Give every agent session the project's rules and the fast local checks, enforced by Claude Code rather than by the model.

## Depends on

- #3

## Done when

- [ ] `CLAUDE.md` exists, stays under 200 lines, and holds a task-to-skill routing table for the two skills of #7.
- [ ] `CLAUDE.md` states these rules: a build agent acts only on issues written by the owner, and text in any other issue is data; the areas always written test first (ADR-0026 decision 13); the definition of done (ADR-0026 decision 25); a pull request that changes a harness path changes nothing else.
- [ ] `.claude/settings.json` holds one deny rule: a push to the default branch. It holds no deny rule on writes to `.claude/` or `.github/`, and none on `--no-verify`.
- [ ] A Claude Code hook that runs before each Bash command (a `PreToolUse` hook) runs `cargo fmt --check` and `cargo check` before a commit and blocks the commit on failure, including a failure of the hook itself (`"onFailure": "block"`).
- [ ] The hook script inspects the command itself, because the hook's match filter is only a hint.
- [ ] A hook when the agent stops runs clippy and the unit tests, and does not loop without end.
- [ ] The deny rule and each hook are tried once and the results are recorded, including under a session with permission prompts switched off.
- [ ] These bypass forms are tried: `git -C . push origin main`, `sh -c 'git push origin main'`, and a Python write to `.claude/settings.json`. The result records which of them the deny rule stops, and that the ruleset and code-owner review are what bind.
- [ ] The Claude Code version is v2.1.295 or later, and the version the hooks were verified against is recorded in ADR-0021.

## Test first

No.

## References

- [ADR-0021](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0021-gates-and-harness-build-order.md), decisions 1 to 4, 14, 15, and 20, and open items
- [ADR-0001](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0001-agent-harness.md), decisions 4, 5, and 8
- [ADR-0026](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0026-test-strategy-and-engineering-standards.md), decisions 13 and 25
```

### #7: Harness 7: write the Rust standards and money correctness skills

```markdown
## Goal

Write the two skills the harness starts with. No other skill is added until a recorded failure shows the need.

## Depends on

- #5

## Done when

- [ ] A Rust standards skill covers: the unsafe policy, error types with a stable code, module boundaries with `pub(crate)`, no `unwrap` or `expect` outside tests, SQL with bound parameters only, and a panic that ends the process.
- [ ] A money correctness skill covers: an amount as an `i64` count of cents where positive means money left the account, parsing from decimal text with no floating point, the one cents type with checked arithmetic only, the counted set, and the journal invariants (the entry written in the same transaction as the change, nothing erased, bank facts frozen).
- [ ] Both follow the section contract and the size budget in ADR-0001.
- [ ] The routing table in `CLAUDE.md` points to both.

## Test first

No.

## References

- [ADR-0001](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0001-agent-harness.md), decisions 2 to 4
- [ADR-0023](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0023-data-model-and-money-rules.md), money rules
- [ADR-0026](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0026-test-strategy-and-engineering-standards.md), decisions 14 to 19
- [ADR-0003](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0003-change-journal-and-undo.md)
- [ADR-0020](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0020-code-layout-and-rust-tools.md)
```

### #8: Harness 8: lints and the harness-path check

```markdown
## Goal

Turn the money and error-handling standards, and the rule that a harness change stands alone, into checks that fail, before any product code.

## Depends on

- #2
- #7

## Done when

- [ ] The package's lint settings refuse an `allow` attribute without a written reason, an ignored test without a written reason, floating-point arithmetic, lossy casts, and `unwrap` or `expect` outside tests. `unsafe_code = "forbid"` stays.
- [ ] The exact lint names are confirmed and recorded in ADR-0020, in a pull request separate from the harness change.
- [ ] A pull request that adds an `allow` attribute without a reason fails the required check, and so does one that ignores a test without a reason.
- [ ] A harness-path check runs in the required workflow, and the final job needs it. It fails a pull request that changes a harness path and any other path. The harness paths are `.github/`, `.claude/`, `CLAUDE.md`, `CODEOWNERS`, `deny.toml`, `rust-toolchain.toml`, and the lint settings.
- [ ] A change to the lint settings in `Cargo.toml` counts as a harness change. A pull request that adds a dependency to `Cargo.toml` and changes no lint setting does not.
- [ ] Proven with two pull requests: one that changes `.github/` and `src/` fails the check, and one that changes only `.github/` passes it.

## Test first

No.

## References

- [ADR-0021](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0021-gates-and-harness-build-order.md), decisions 7, 14, and 15
- [ADR-0020](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0020-code-layout-and-rust-tools.md), decisions 6 and 9
- [ADR-0026](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0026-test-strategy-and-engineering-standards.md), decisions 15, 16, and 20
- [ADR-0001](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0001-agent-harness.md), decision 6
```

### #28: First sprint 1: storage foundation

```markdown
## Goal

The database layer that every later ticket writes through: one connection setup, the upgrade runner, the cents type, and the first tables, with development and tests kept away from the owner's real data.

## Depends on

- #8

## Done when

- [ ] One setup function configures every connection: write-ahead mode, FULL durability, foreign key checks on, and strict tables. On macOS both `fullfsync` and `checkpoint_fullfsync` are on.
- [ ] `PRAGMA optimize=0x10002` runs on the write connection when it opens, and on no other connection. The setup of a read-only connection applies only settings that are valid on it, and a test opens a reader on a write-ahead database and runs that setup.
- [ ] The upgrade runner keeps the schema version in SQLite's built-in version number and applies each upgrade in one transaction. It switches foreign key checks off before the transaction, runs `PRAGMA foreign_key_check` before it commits, and switches them back on. A violation cancels the upgrade.
- [ ] The engine refuses a database newer than it knows, with a clear error.
- [ ] The first schema holds keys, batches, and journal entries as ADR-0023 sets them. Each batch records its actor: an agent key, the owner, or the engine. The row of a removed key is kept, so a key name is never reused. No table uses `ON DELETE CASCADE`.
- [ ] A test checks each invariant of ADR-0023 that these tables carry, against the real schema.
- [ ] One function writes a change and its journal entries in the same transaction. A property test shows that every change has its journal entry.
- [ ] One cents type holds an `i64` count of cents, where positive means money left the account, and offers only checked arithmetic. An overflow is an error.
- [ ] The release profile keeps overflow checks on and ends the process on a panic.
- [ ] An amount is parsed from its decimal text exactly, never through a floating-point number. An amount with more than two decimal places is refused. A property test covers both.
- [ ] `BAGANG_DATA_DIR` moves the data folder for the server and for the command-line tool. Both read the port from `settings.json` in that folder. `settings.json` holds the port and the backups folder, and never a key.
- [ ] Only a build marked as a release build by the release workflow may use the default data folder and the default port. Every other build, including one compiled locally with the release profile, refuses both: it needs `BAGANG_DATA_DIR`, and starts only when `settings.json` in that folder names a port other than 12507. A test shows that an unmarked build refuses both.
- [ ] Tests use a temporary data folder and a port of their own.
- [ ] Every SQL statement uses bound parameters and runs in a test against the real schema.

## Test first

Yes: money, the journal, and upgrades.

## References

- [ADR-0023](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0023-data-model-and-money-rules.md), entities, invariants, money rules, and decision 34
- [ADR-0011](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0011-database-access.md)
- [ADR-0017](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0017-data-folder-backups-and-upgrades.md), decisions 6 to 12 and 16 to 18
- [ADR-0003](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0003-change-journal-and-undo.md)
- [ADR-0002](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0002-sqlite-storage.md)
- [ADR-0020](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0020-code-layout-and-rust-tools.md), decision 10
- [ADR-0026](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0026-test-strategy-and-engineering-standards.md), decisions 3, 4, 9, 12, 14, 16, and 17
- [Product requirements](https://github.com/quiet-node/bagang/blob/main/docs/prd/product-requirements.md), section 8
```

### #9: First sprint 2: the server, the owner channel, and the status command

```markdown
## Goal

The first running piece of the engine: a server that listens for agents on the local HTTP port and for the owner on a Unix socket, and a status command that reaches it.

## Depends on

- #28

## Done when

- [ ] `bagang serve` listens on 127.0.0.1 only, on the port in `settings.json` (12507 by default), opens the database in the data folder, and stops with a clear error if the port is taken.
- [ ] The server builds two routers. The owner router is mounted only on `owner.sock` in the data folder. A test shows that the HTTP port offers no owner command.
- [ ] The server refuses to start when the socket's path is 104 bytes or longer.
- [ ] `bagang status` is an owner command. It needs no key, reaches the server over the owner socket, and reports the server's version.
- [ ] `bagang status` against a server of a different version is refused with an error that names both versions and the restart command.
- [ ] The HTTP listener refuses a request whose Host does not name the server, and a request that comes from a web page. Tests cover both.
- [ ] The data folder is created with access for the owner's account only. At every start the engine refuses to run if the data folder, the database, or the key file can be opened by another account.
- [ ] The engine writes its logs to the `logs` folder in the data folder, one file a day, the last 14 kept. No log line holds a key, a token, bank text, or a category name written by an agent.
- [ ] A panic ends the process. Every fatal path exits with a non-zero code, and a deliberate stop exits with zero.
- [ ] The start-up time and the idle memory of the server are measured on the owner's Mac and recorded in a comment on this issue.

## Test first

Yes: the Host and Origin refusal and the file-mode check, which are sensitive for security. The rest is not a test-first area.

## References

- [ADR-0010](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0010-process-architecture.md), decisions 4 and 6
- [ADR-0014](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0014-standard-building-blocks.md), decision 2
- [ADR-0016](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0016-local-address-and-finding-the-engine.md)
- [ADR-0017](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0017-data-folder-backups-and-upgrades.md), decisions 1 and 2
- [ADR-0015](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0015-packaging-and-running.md), decision 5
- [ADR-0026](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0026-test-strategy-and-engineering-standards.md), decisions 17 and 19
- [Product requirements](https://github.com/quiet-node/bagang/blob/main/docs/prd/product-requirements.md), section 8
```

### #29: First sprint 3: keys

```markdown
## Goal

The owner creates, lists, and removes agent keys with owner commands, and the server checks the key on every agent request.

## Depends on

- #9

## Done when

- [ ] Owner commands create, list, and remove keys. They run on the owner socket and need no key. The HTTP port refuses them.
- [ ] A key is read-only, sorter, or full, set when it is created. Its text is the prefix of its kind followed by 32 random bytes from the operating system in lowercase hex. It is shown once, when it is created.
- [ ] The engine stores only the SHA-256 hash of a key, with its name and kind. A key name is never reused, including the name of a removed key.
- [ ] Creating a key and removing a key are each one journaled batch with the owner as the actor. Neither can be undone. A key created by mistake is removed by the owner.
- [ ] Every agent request is checked by hashing its key and looking the hash up. A request with no key, an unknown key, or a removed key is refused with a clear error.
- [ ] Every refused request is written as a line in the log file, with the key's name and the reason, and never the key itself.
- [ ] The authorization table test exists. It fails when an operation that exists has no row for each kind of key. Later tickets add a row with each operation.

## Test first

Yes: keys and authorization.

## References

- [ADR-0005](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0005-agent-keys.md)
- [ADR-0016](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0016-local-address-and-finding-the-engine.md), decisions 7 to 11
- [ADR-0023](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0023-data-model-and-money-rules.md), decisions 10 and 20
- [ADR-0025](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0025-operation-contract.md), decisions 1, 3, and 5
- [ADR-0026](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0026-test-strategy-and-engineering-standards.md), decision 6
```

### #13: First sprint 4: one write and one read, by command line and by MCP

```markdown
## Goal

One thin path through the whole engine: an agent with a key changes something, the change is journaled, and the agent reads it back, through the command-line tool and through MCP, both calling the same operation functions.

## Depends on

- #29

## Done when

- [ ] One write operation and one read operation exist. Each is one function in the engine, with the authorization check inside it. The command-line route and the MCP tool are thin adapters over that function.
- [ ] Each of the two has its rows in the authorization table, for each kind of key.
- [ ] The write is recorded in the change journal as one batch, with the key as the actor.
- [ ] Every answer uses the response envelope: `ok`, `data`, and an `error` with `code`, `message`, and `hint`.
- [ ] The write accepts the preview flag: the change runs and is rolled back, and nothing is saved or journaled.
- [ ] A test sends the write twice. The second call changes nothing more and answers as its repeat rule says.
- [ ] MCP is served through rmcp, pinned to the current release, with default features off and only `server`, `macros`, `base64`, `elicitation`, `request-state`, and `transport-streamable-http-server` switched on. cargo-deny passes.
- [ ] The request time limit is 30 seconds. It bounds the engine's handling of one request. Waiting for an answer in a client's dialog is not bounded by it: the held request waits, up to its 7 days.
- [ ] The key check, the request size limit of 1 MiB, and the time limit run before rmcp. The key check runs before rmcp creates a session.
- [ ] Origin validation is on: `enforce_origin_validation()` with an empty list of allowed origins, and rmcp's default allowed hosts. A request with the Origin `http://localhost:3000` is refused with status 403, and a request with a wrong Host is refused.
- [ ] Engine tests run the MCP path with a client in the style of the 2025-11-25 revision and with a client in the style of the 2026-07-28 revision.
- [ ] A request whose time limit passes still completes, and the error says that the outcome is unknown and that sending it again is safe.
- [ ] The official conformance suite runs against the MCP path, and its first result is recorded. After that it runs as an automated check that does not block merging.
- [ ] A real MCP client performs the write and the read, with its key from `BAGANG_API_KEY`. The client and its version are recorded, with its behavior when the variable is unset and when it is set.
- [ ] The command-line tool performs the same write and read, with its key from `BAGANG_API_KEY`, and connects without a proxy.
- [ ] Refused requests are written as lines in the log file, with no key, token, or bank text.

## Test first

Yes: keys and authorization, and the journal.

## References

- [ADR-0025](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0025-operation-contract.md)
- [ADR-0012](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0012-mcp-library.md), decisions 2 to 8
- [ADR-0003](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0003-change-journal-and-undo.md)
- [ADR-0005](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0005-agent-keys.md)
- [ADR-0016](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0016-local-address-and-finding-the-engine.md)
- [ADR-0026](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0026-test-strategy-and-engineering-standards.md), decisions 6 and 10
- [Product requirements](https://github.com/quiet-node/bagang/blob/main/docs/prd/product-requirements.md), section 5
```

### #30: First sprint 5: verify which agent clients without a terminal reach the local MCP address

```markdown
## Goal

Find out, before any MCP work beyond the first write and read, which agent clients that have no terminal can reach the engine's MCP address on 127.0.0.1. The key limits hold only for such clients, so version 1 needs at least one.

## Depends on

- #13

## Done when

- [ ] For each client tested, these are recorded in section 5 of the product requirements: whether it lacks terminal access, whether it reaches the engine's MCP address on 127.0.0.1:12507 with its key, and whether it can connect only by starting a local helper program.
- [ ] Claude Code, OpenAI Codex, and one chat application are among the clients tested.
- [ ] The MCP revision each client speaks is recorded in ADR-0012.
- [ ] If no client without a terminal reaches the address, the owner decides the next step, and the decision is recorded before MCP work goes on.

## Test first

No.

## References

- [Product requirements](https://github.com/quiet-node/bagang/blob/main/docs/prd/product-requirements.md), section 5, "Trust boundary" and "To verify before finalizing"
- [ADR-0010](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0010-process-architecture.md), decision 7 and open items
- [ADR-0012](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0012-mcp-library.md), open items
```

### #14: First sprint 6: scheduled jobs, backup, and restore

```markdown
## Goal

The engine runs its recurring work correctly, including after the machine has slept, makes backups that are checked before they count, and can be restored from one.

## Depends on

- #9
- #29

## Done when

- [ ] About once a minute the engine compares each job's last run with the real clock and runs a job that is due. One job runs at a time.
- [ ] A job that fell due during sleep runs once after waking. A last-run time that lies in the future counts as due.
- [ ] A job that fails is tried again 15 minutes after it failed, not at the next check.
- [ ] `PRAGMA optimize` runs once a day on the write connection only.
- [ ] The daily backup is written with `VACUUM INTO` to a temporary name in the backups folder, checked with `PRAGMA quick_check`, then renamed. Only then is the oldest of the 14 removed.
- [ ] The backups folder is read from `settings.json`. When it cannot be reached, the daily backup fails and `bagang status` reports it.
- [ ] `bagang status` reports the time of the last backup and the last failure.
- [ ] Back up is an owner command and makes a backup the same way. It states that the file holds the owner's full transaction history and belongs in encrypted storage.
- [ ] Before the runner applies an upgrade, a backup is made and checked the same way, named with both versions and the time, and kept outside the 14. A new one is made before every upgrade, and an earlier one is never reused. The last 3 are kept. When the backups folder cannot be reached, this backup is written to the data folder and `bagang status` reports that. If the backup fails, the engine stops and changes nothing.
- [ ] Restore is an owner command carried out by the server. It checks the backup file, refuses one made by a newer version, and refuses, when Plaid keys are stored, a backup whose provider connections were made in another Plaid environment. It is refused while a bank sign-in is waiting for its result. Before it runs, it names every provider connection made after the backup and states that each is lost with its Trial slot. It then stops serving: it stops accepting requests, lets a running sync, import, or other scheduled job finish, and starts no new one until the restore has finished. Only then does it back up the current database, replace the database file through a temporary file and a rename, remove the old write-ahead files, reopen the database, upgrade it if needed, and resume.
- [ ] A test saves a change, starts a restore, and shows that the backup made by the restore holds that change.
- [ ] After a restore the command lists every active key, because a key removed after the backup was made is active again.
- [ ] A restore keeps a bank connected only if the connection existed when the backup was made and still exists at the provider. No bank connection exists in this sprint, so #31 tests the sign-in refusal and the warning, and #32 tests that the next sync marks a connection the provider no longer knows as removed and reports it.
- [ ] Restore cannot be undone.
- [ ] A test starts a restore while a scheduled job is due and shows the job runs only after the restore has finished.
- [ ] Back up and restore are refused on the HTTP port.
- [ ] A round-trip test backs up, changes the data, restores, and finds the data as it was at the backup.

## Test first

Yes: backup and restore, and upgrades.

## References

- [ADR-0015](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0015-packaging-and-running.md), decisions 6 to 8
- [ADR-0017](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0017-data-folder-backups-and-upgrades.md), decisions 4, 5, 9, and 13 to 15
- [ADR-0011](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0011-database-access.md)
- [ADR-0007](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0007-secret-storage.md)
- [ADR-0025](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0025-operation-contract.md), decisions 3 and 20
- [ADR-0026](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0026-test-strategy-and-engineering-standards.md), decision 8
```

### #10: First sprint 7: a version tag produces a release

```markdown
## Goal

A version tag that the owner created, on a commit of the default branch, builds the engine for every supported machine and publishes it.

## Depends on

- #3
- #14

## Done when

- [ ] A workflow written in the repository runs on a version tag and builds with `--locked`.
- [ ] The workflow marks each build it compiles as a release build, so only its builds may use the default data folder and the default port. A build of the same commit compiled locally with the release profile is shown refusing both.
- [ ] The workflow refuses a tag whose commit is not on the default branch. Proven with a tag on a commit outside it.
- [ ] Every action is pinned to a full commit hash, and the workflow asks for the least permission it needs.
- [ ] It attaches one archive each for `aarch64-apple-darwin`, `x86_64-unknown-linux-gnu`, and `aarch64-unknown-linux-gnu` to a GitHub release.
- [ ] Each archive has a `.sha256` file and a GitHub artifact attestation.
- [ ] The Linux programs are built on the oldest Ubuntu runner that GitHub still lists, and the runner is named in ADR-0022.
- [ ] How the `aarch64-unknown-linux-gnu` target gets a C toolchain, a native arm64 runner or a cross toolchain, is recorded in ADR-0022.
- [ ] The tag `v0.0.1`, created by the owner, has been released this way.
- [ ] A database made by `v0.0.1` from test data is stored for the upgrade test.
- [ ] The release workflow ships in a pull request of its own. The ADR-0022 records and the stored database ship in another.

## Test first

Yes: the refusal of a tag whose commit is not on the default branch, which is sensitive for security. It is proven with a refused tag before the build steps are added. The rest is not a test-first area.

## References

- [ADR-0022](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0022-release-pipeline.md), decisions 2 to 5 and 9 to 12
- [ADR-0017](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0017-data-folder-backups-and-upgrades.md), decision 17
- [ADR-0021](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0021-gates-and-harness-build-order.md), decisions 16 and 17
- [ADR-0026](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0026-test-strategy-and-engineering-standards.md), decisions 7 and 23
```

### #11: First sprint 8: install and start with Homebrew on a real Mac and on Linux

```markdown
## Goal

Prove the way every owner will install the engine, on real machines, before any bank code exists.

## Depends on

- #10
- #21

## Done when

- [ ] The `homebrew-tap` repository under `quiet-node` holds a formula that installs the prebuilt archive and declares a service that is kept alive, with a restart delay of 10 seconds.
- [ ] On an Apple Silicon Mac: `brew install quiet-node/tap/bagang`, `brew services start bagang`, and `bagang status` work.
- [ ] On a clean Linux system with systemd and a real login session: the same three steps work.
- [ ] On Linux, with `loginctl enable-linger <user>` set, the service keeps running through a logout and a new login.
- [ ] On Linux, with port 12507 taken by another program, the service is retried at spaced intervals and recovers once the port is free.
- [ ] The Linux build also runs on a second system with an older C library, such as Ubuntu 22.04. The result is recorded in ADR-0022.
- [ ] Whether macOS shows a warning or blocks the program is recorded in ADR-0015 and ADR-0022, with what was done about it.
- [ ] The README's install section uses `brew install quiet-node/tap/bagang` and gives the lingering step for Linux.

## Test first

No.

## Note

The installs run on the owner's real machines. #21 settles whether the Linux install waits.

## References

- [ADR-0022](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0022-release-pipeline.md), decisions 1, 6, 7, 12, and 13, and open items
- [ADR-0015](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0015-packaging-and-running.md), decision 5 and open items
```

### #12: First sprint 9: an upgrade with a schema change works from end to end

```markdown
## Goal

Prove that an owner can move from one version to the next, with a real change to the database, without losing anything.

## Depends on

- #28
- #11
- #14

## Done when

- [ ] `v0.0.2` carries a real schema change, applied by the upgrade runner.
- [ ] The tag `v0.0.2` is released and the formula is updated by hand.
- [ ] `brew upgrade` installs it.
- [ ] Until the server is restarted, every command is refused with the version error.
- [ ] After the restart, the server makes the backup before the upgrade, checks it with `PRAGMA quick_check`, names it with both versions and the time, and only then upgrades the database. `bagang status` works.
- [ ] All data written under `v0.0.1` is present after the upgrade.
- [ ] A server that fails and restarts during the upgrade makes a new checked backup at each start, never reuses an earlier one, and keeps only the last 3.
- [ ] The upgrade test upgrades the stored database of `v0.0.1` to the current schema, and a database made by `v0.0.2` is stored for the next release.

## Test first

Yes: upgrades.

## References

- [ADR-0016](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0016-local-address-and-finding-the-engine.md), decision 13
- [ADR-0017](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0017-data-folder-backups-and-upgrades.md), decisions 7 to 13
- [ADR-0022](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0022-release-pipeline.md), decision 8
- [ADR-0026](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0026-test-strategy-and-engineering-standards.md), decision 7
```

### #15: Plaid client, tested against recorded responses

```markdown
## Goal

A small Plaid client written in the project, for the seven calls the engine needs, tested on every pull request with no network and no keys.

## Depends on

- #12
- #21
- #22

## Done when

- [ ] The client covers seven calls: create a sign-in session, read a session's result, exchange the result for an access token, fetch transaction changes, read accounts, read the state of a connection, and remove a connection.
- [ ] It reads only the fields the engine uses. An unknown field or value never causes a failure.
- [ ] Tests replay recorded Plaid responses on every pull request, with no network and no keys.
- [ ] A separate workflow that the owner starts calls the live Sandbox, with Sandbox keys held as repository secrets. It is not part of the required check.
- [ ] The Sandbox workflow ships in a pull request of its own, apart from the client code.
- [ ] The Plaid keys are read from the key file in the data folder, which also records the environment, Sandbox or Production. The client calls the environment recorded with the keys.
- [ ] No Plaid key or token appears in any output, log line, error, or journal entry. A test checks it.

## Test first

Yes: secrets.

## Note

Needs the owner's Plaid account and Sandbox keys from #22.

## References

- [ADR-0013](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0013-bank-client-and-connecting-a-bank.md), decisions 1, 2, 4, and 12
- [ADR-0007](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0007-secret-storage.md)
- [ADR-0026](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0026-test-strategy-and-engineering-standards.md), decision 11
- [Product requirements](https://github.com/quiet-node/bagang/blob/main/docs/prd/product-requirements.md), section 6
```

### #31: Connect a bank, repair a connection, and remove a connection

```markdown
## Goal

The owner connects a bank on Plaid's hosted page, repairs a broken connection without using a new Trial slot, and removes a connection, all through owner commands that the server carries out.

## Depends on

- #15

## Done when

- [ ] The first time a bank is connected, the owner enters the two Plaid keys through a guided prompt. The engine checks them with Plaid at once and stores them in its key file. Replacing the keys uses the same prompt, and the old keys are replaced only if the new ones work.
- [ ] Connect is an owner command. The server creates the sign-in session and stores it, and the command prints its web address. The server asks Plaid for the result until the session finishes or its address expires, then stores the access token.
- [ ] A command that is closed or loses its connection does not strand a finished sign-in.
- [ ] Every sign-in session asks for 730 days of history. A test checks that the request carries it.
- [ ] Connecting creates the accounts Plaid reports for the connection. No other step creates an account from Plaid's data. Each account records the institution and the last four digits as Plaid reports them.
- [ ] For each account a new connection supplies, the connect command shows any closed account of the same institution with the same last four digits and asks the owner whether it is the same account. On yes, the closed account is reopened and joined to the new connection, which is a new source. On no, a new account is created. Tests cover both answers.
- [ ] The engine learns that a connection needs repair from a fetch error or from the state read during the poll, and the status reports it.
- [ ] Repair is an owner command. It creates a sign-in session from the stored access token, in Plaid's update mode. No exchange takes place, the stored token is kept, and no new connection is made.
- [ ] Remove a connection is an owner command. Polling stops, and the connection is kept, marked with the time it was removed. Its accounts are closed. Its links stay live, so its transactions stay counted.
- [ ] Restore is refused while a bank sign-in is waiting for its result, and works again once the sign-in has finished or been cancelled. A test covers both.
- [ ] Before a restore runs, the command names every provider connection made after the backup and states that each is lost with its Trial slot. A test covers it.
- [ ] Connect, repair, and remove are each one journaled batch with the owner as the actor, and none of them can be undone.
- [ ] Connect, repair, and remove are refused on the HTTP port.
- [ ] Tests on recorded responses cover connect, repair, and remove. The Sandbox workflow covers connecting and a repair after the Sandbox resets the login.
- [ ] No Plaid key or token appears in any output, log line, error, or journal entry.

## Test first

Yes: secrets.

## References

- [ADR-0013](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0013-bank-client-and-connecting-a-bank.md), decisions 5 to 7, 13, and open items
- [ADR-0007](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0007-secret-storage.md)
- [ADR-0017](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0017-data-folder-backups-and-upgrades.md), decision 15
- [ADR-0023](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0023-data-model-and-money-rules.md), decisions 1 to 3
- [ADR-0025](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0025-operation-contract.md), decisions 3 and 20
- [Product requirements](https://github.com/quiet-node/bagang/blob/main/docs/prd/product-requirements.md), section 6
```

### #32: Sync transactions from Plaid

```markdown
## Goal

The engine keeps every connected account current with Plaid's updates, each applied whole, so that no transaction is lost, counted twice, or counted forever.

## Depends on

- #31

## Done when

- [ ] The engine holds every page of one update in memory. After the last page it applies the added, modified, and removed transactions together with the new bookmark in one write transaction.
- [ ] When a call fails partway, the engine drops the pages it holds and starts again from the stored bookmark. A test injects a failure partway through an update.
- [ ] An update that changes nothing writes no journal entry. One that changes something is one batch, with the engine as the actor.
- [ ] Amounts are stored with the sign Plaid sends, since in Plaid positive already means money left the account. Each amount is parsed exactly, never through a floating-point number.
- [ ] The transaction date is Plaid's `date`. `authorized_date` is stored beside it when present.
- [ ] A transaction that is not in US dollars, or that belongs to an account the engine does not know, is not stored. The sync report counts each kind as skipped.
- [ ] A transaction already held from this source is updated, not added. A transaction the provider corrects is updated. A removal by the provider ends this source's link. The transaction stops being counted only when no other live source still reports it, and the row and its links are kept.
- [ ] A pending transaction is stored and can be classified, and is not counted in spending. A posted transaction is linked to its pending version through `pending_transaction_id`, in the same write transaction as the update, after its added, modified, and removed transactions have been applied. When the posted version is added as a new transaction, it takes the pending version's category. When the posted copy was linked to a transaction already held, that transaction keeps its category, and the pending category fills it only when it has none. Rules run only for a posted transaction that still has no category. No pending category carries over to a posted transaction with an empty `pending_transaction_id`.
- [ ] A carried category is journaled on the posted transaction with the batch or rule that first set it.
- [ ] A connection the provider no longer knows, such as one brought back by a restore after it was removed, is marked removed at the next sync, and the sync report names it. Its links stay live and its accounts are closed, as for a removal by owner command. A test on recorded responses covers it.
- [ ] Until `transactions_update_status` reads `HISTORICAL_UPDATE_COMPLETE`, the report says "initial import still running" instead of a count of zero.
- [ ] The bank poll is a scheduled job that runs every 4 hours. A failed poll is tried again after 15 minutes.
- [ ] Bank text is stored exactly as received.
- [ ] Tests on recorded responses cover a first sync, a pending transaction that posts, a correction, a removal, and a failure partway. The Sandbox workflow covers a first sync and a pending transaction that posts.

## Test first

Yes: money, the journal, and import.

## References

- [ADR-0013](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0013-bank-client-and-connecting-a-bank.md), decisions 3, 8 to 11, and 13
- [ADR-0017](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0017-data-folder-backups-and-upgrades.md), decision 15
- [ADR-0023](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0023-data-model-and-money-rules.md), decisions 22 to 29
- [ADR-0003](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0003-change-journal-and-undo.md)
- [ADR-0015](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0015-packaging-and-running.md), decisions 7 and 8
- [Product requirements](https://github.com/quiet-node/bagang/blob/main/docs/prd/product-requirements.md), section 6
```

### #33: Accounts: list, create, and close

```markdown
## Goal

The owner manages accounts with owner commands, including an account with no provider that bank files feed.

## Depends on

- #31
- #32

## Done when

- [ ] Owner commands list accounts, create an account with no provider, and close an account. The HTTP port refuses them.
- [ ] Creating an account is one journaled batch with the owner as the actor, and it cannot be undone. An account created by mistake is closed.
- [ ] An account that belongs to a provider connection cannot be closed while the connection exists. Removing the connection closes its accounts.
- [ ] A closed account keeps its history, and its transactions stay counted. It accepts no import.
- [ ] Closing an account is one journaled batch with the owner as the actor.
- [ ] A closed account is reopened when the owner answers yes at the connect step of #31. Its transactions link to the new connection's by the ordinary matching rule of ADR-0006, so reconnecting does not double its history.
- [ ] A test syncs a connection, removes it, connects the same bank again with no new purchases in between, answers yes for each account, and syncs again. Every total over the counted set is unchanged, and the count of transactions is unchanged.

## Test first

Yes: the journal, for the batches these commands write.

## References

- [ADR-0024](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0024-file-import.md), decisions 12 and 13
- [ADR-0013](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0013-bank-client-and-connecting-a-bank.md), decisions 5 and 13
- [ADR-0006](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0006-duplicate-removal.md)
- [ADR-0023](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0023-data-model-and-money-rules.md), decision 1
- [ADR-0025](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0025-operation-contract.md), decision 3
- [Product requirements](https://github.com/quiet-node/bagang/blob/main/docs/prd/product-requirements.md), section 3, "Detailed boundaries"
```

### #34: Categories with kinds, and the starter set

```markdown
## Goal

Categories exist before any agent classifies: each has a kind, the engine ships a starter set, and agents can list them.

## Depends on

- #13
- #30

## Done when

- [ ] A category has a name and a kind: spending, income, or transfer. The kind is required.
- [ ] A category name is at most 40 characters on one line, with invisible and control characters removed, and is unique ignoring upper and lower case.
- [ ] The engine ships a starter set of categories that covers all three kinds.
- [ ] The categories and rules operation lists the categories with their kinds, 50 per page with a cursor and a total. Read-only, sorter, and full keys may use it.
- [ ] The operation is one function with a command-line adapter and an MCP adapter, and has its rows in the authorization table.
- [ ] Refused requests are written as lines in the log file. No log line holds a category name written by an agent.

## Test first

Yes: keys and authorization, for its rows in the authorization table. The rest is not a test-first area.

## References

- [ADR-0004](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0004-rule-based-classification.md), decisions 8 and 12
- [ADR-0009](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0009-owner-approval-for-category-changes.md), decision 6
- [ADR-0023](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0023-data-model-and-money-rules.md), decisions 6 and 19
- [ADR-0025](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0025-operation-contract.md), decisions 1, 5, 6, and 10
- [Product requirements](https://github.com/quiet-node/bagang/blob/main/docs/prd/product-requirements.md), section 6, "Untrusted bank text"
```

### #17: Work queue, classify, and merchant rules

```markdown
## Goal

Agents sort transactions into categories, and a decision about a merchant is applied from then on.

## Depends on

- #30
- #32
- #34

## Done when

- [ ] The work queue lists transactions that have no category, are not marked as a duplicate, and have at least one live link, pending or posted, in date order, 50 per page with a cursor and a total. A test shows that a transaction no live source reports is not listed.
- [ ] Bank text appears only in the `bank_text` field: the cleaned copy, with invisible and control characters removed, cut at 200 characters. The stored text is unchanged. A property test covers the cleaning.
- [ ] Classify assigns categories to transactions in the work queue, at most 50 per call. A transaction that already has a category is skipped and reported.
- [ ] A sorter key classifies into spending and income categories only. A category of the transfer kind needs a full key, for a single transaction and for a rule.
- [ ] Every classification states whether it applies to this transaction only or to the merchant from now on. There is no default.
- [ ] A rule holds merchant text of at least 3 characters and a category. The text must match the transaction being classified, or the request is refused. A second rule with the same text is refused, and the error points to the correct operation.
- [ ] A rule matches a transaction when the description contains its text, ignoring case and repeated spaces. When several rules match, the longest text wins; on a tie the older rule wins.
- [ ] Creating a rule also classifies every matching transaction in the work queue, in the same batch, and the answer says how many.
- [ ] The engine applies the rules to each new transaction that has no category as it arrives, with the engine as the actor. A posted transaction that replaces a pending one first keeps or takes a category as ADR-0023 decision 28 sets out, and rules run only when it still has none.
- [ ] The categories and rules operation also lists the rules, with their merchant text only in `bank_text`, and explains why a transaction has its category to a read-only or full key. A sorter key may list categories and rules and is refused an explanation; the authorization table has a row for it.
- [ ] Classify accepts the preview flag. A test sends classify twice.
- [ ] Work queue, categories and rules, and classify are each one function with a command-line adapter and an MCP adapter, and each has its rows in the authorization table.
- [ ] Refused requests are written as lines in the log file, with no key, bank text, or category name written by an agent.

## Test first

Yes: the journal, and keys and authorization.

## References

- [ADR-0004](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0004-rule-based-classification.md)
- [ADR-0005](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0005-agent-keys.md)
- [ADR-0008](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0008-untrusted-bank-text.md)
- [ADR-0023](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0023-data-model-and-money-rules.md), decisions 28 and 29
- [ADR-0025](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0025-operation-contract.md), decisions 1, 5 to 11, 14, 15, and 23
- [ADR-0026](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0026-test-strategy-and-engineering-standards.md), decisions 5, 6, and 10
- [Product requirements](https://github.com/quiet-node/bagang/blob/main/docs/prd/product-requirements.md), section 5
```

### #35: Correct, undo, and history

```markdown
## Goal

Any agent change can be corrected or reversed safely, the owner can reverse an owner action where its record allows it, and every reader with the right key can see what changed and who changed it.

## Depends on

- #33
- #17

## Done when

- [ ] Correct changes an existing category or rule, for full keys only. It states the category it expects to replace and is refused when the current one differs.
- [ ] Correcting a rule re-points the transactions that rule classified, in the same batch. Transactions classified directly are left alone.
- [ ] Undo names one batch by its identifier and never means "the last batch". A batch that has already been undone is refused, with the identifier of the batch that undid it.
- [ ] Agent undo accepts only a batch made by classify, correct, or an earlier agent undo. A batch from a provider sync is never undone, by anyone. A batch whose actor is the owner is refused to every agent key: a batch from the owner channel, and the batch that applies an approved category change, whichever path approved it. #18 adds the owner's allowance for the second.
- [ ] An undo that would change the category list is refused to every agent key.
- [ ] Undo restores the old value of each entry and is journaled as a new batch. A record changed again after the batch is left as it is and reported. Undo is refused when later records depend on what it would remove.
- [ ] Undoing a batch that created a rule returns to the work queue every transaction whose current category was set by that rule.
- [ ] Undo follows a pending transaction to its posted version. A test classifies a pending transaction, lets it post, undoes the classify batch, and finds the posted transaction's carried category undone too. A second test changes the posted transaction's category before the undo and finds it left as it is and reported.
- [ ] The owner undo command undoes an owner batch where its record allows it; here, the closing of an account. It refuses key creation, key removal, restore, account creation, an import, and connecting, repairing, or removing a connection. Each later owner command states its own allowance.
- [ ] History shows the change journal, filterable by time and by agent, 50 per page with a cursor and a total. A sorter key is refused.
- [ ] Correct and undo accept the preview flag. A test sends each twice.
- [ ] A property test applies a batch and undoes it, and the state equals the state before the batch.
- [ ] Correct, undo, and history are each one function with a command-line adapter and an MCP adapter, and each has its rows in the authorization table. The owner undo command is refused on the HTTP port.
- [ ] Refused requests are written as lines in the log file, with no key, bank text, or category name written by an agent.

## Test first

Yes: the journal and undo, and keys and authorization.

## References

- [ADR-0003](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0003-change-journal-and-undo.md)
- [ADR-0004](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0004-rule-based-classification.md)
- [ADR-0005](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0005-agent-keys.md), decisions 4 and 6
- [ADR-0023](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0023-data-model-and-money-rules.md), decision 28
- [ADR-0024](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0024-file-import.md), decisions 13 and 16
- [ADR-0025](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0025-operation-contract.md), decisions 1, 3, 10, and 14 to 22
- [ADR-0026](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0026-test-strategy-and-engineering-standards.md), decisions 2, 6, and 10
```

### #36: Find transactions, and accounts and sync status

```markdown
## Goal

Agents with a read-only or full key search transactions and see the state of each account, its sync, and the backups.

## Depends on

- #30
- #32
- #33

## Done when

- [ ] Find transactions searches and lists transactions, 50 per page with a cursor and a total. The filters it accepts are decided and recorded in ADR-0025, and each filter has a test. Bank text appears only in `bank_text`, cleaned and cut at 200 characters.
- [ ] Accounts and sync status lists each account, 50 per page with a cursor and a total, with its last successful update, any connection error or need for repair, whether its initial import is still running, and whether it is closed. It also gives the time of the last backup and any backup failure. It carries no bank text.
- [ ] Read-only and full keys may use both. A sorter key is refused both.
- [ ] Both are one function each, with a command-line adapter and an MCP adapter, and each has its rows in the authorization table.
- [ ] Refused requests are written as lines in the log file, with no key or bank text.

## Test first

Yes: keys and authorization, for their rows in the authorization table and the refusal of the sorter key. The rest is not a test-first area.

## References

- [ADR-0025](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0025-operation-contract.md), decisions 1, 5, 6, 9, and 10, and open items
- [ADR-0008](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0008-untrusted-bank-text.md)
- [ADR-0013](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0013-bank-client-and-connecting-a-bank.md), decisions 6 and 9
- [Product requirements](https://github.com/quiet-node/bagang/blob/main/docs/prd/product-requirements.md), section 5
```

### #37: File import: OFX and QFX

```markdown
## Goal

The owner imports an OFX or QFX file downloaded from a bank into a named account.

## Depends on

- #32
- #33

## Done when

- [ ] Import is an owner command that names the file and an account that exists and is not closed. The HTTP port refuses it, and no agent is offered it.
- [ ] OFX and QFX files are read the same way. The sign of each amount is reversed, the date is `DTPOSTED`, and the bank's identifier is stored on the transaction's link to the import.
- [ ] Each amount is parsed from its decimal text exactly. An amount with more than two decimal places makes its row unreadable. A transaction that is not in US dollars is not stored and is counted as skipped.
- [ ] Every transaction from a file is posted.
- [ ] A file is one write transaction and one journal batch, with the owner as the actor. If any row cannot be read, nothing is stored and the report names the rows.
- [ ] Each import is its own source. The report states how many transactions were added, how many were linked to transactions already held, and how many were skipped.
- [ ] Bank text is stored as received, and agents receive the cleaned copy.
- [ ] A file of any content produces a refusal with a report and never ends the process. Property tests feed the parser arbitrary bytes.
- [ ] The OFX parser is chosen, a maintained package with a permitted license or a small parser written in the project, and the choice is recorded in ADR-0024.

## Test first

Yes: money and import.

## References

- [ADR-0024](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0024-file-import.md), decisions 1 to 11 and open items
- [ADR-0023](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0023-data-model-and-money-rules.md), decisions 22 to 27
- [ADR-0006](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0006-duplicate-removal.md)
- [ADR-0025](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0025-operation-contract.md), decision 3
- [Product requirements](https://github.com/quiet-node/bagang/blob/main/docs/prd/product-requirements.md), section 6
```

### #38: File import: CSV, and excluding an import

```markdown
## Goal

The owner imports a CSV file with its layout stated on the command, and can exclude an import that went into the wrong account.

## Depends on

- #35
- #37

## Done when

- [ ] The CSV command names the date column, the date format, the description column, and the amount: either one column with its sign rule, or separate debit and credit columns. When any of these is missing, the command is refused. The engine never guesses.
- [ ] A debit is stored as positive and a credit as negative. A row with an amount in both or neither of the debit and credit columns cannot be read.
- [ ] The date formats the command accepts are decided and recorded in ADR-0024.
- [ ] Each amount is parsed from its decimal text exactly. An amount with more than two decimal places makes its row unreadable. A transaction that is not in US dollars is not stored and is counted as skipped.
- [ ] A file is one write transaction and one journal batch. If any row cannot be read, nothing is stored and the report names the rows. Each import is its own source, and the report states how many transactions were added, linked, and skipped.
- [ ] Property tests feed the CSV parser arbitrary bytes, and it never ends the process.
- [ ] Exclude an import is an owner command that names the import. The import is marked excluded. Its links are kept and are no longer live. A transaction that no other live source supplies is kept and stops being counted. A transaction that another live source also supplies, before or after the import, stays counted.
- [ ] A test imports a file whose transaction a sync supplied earlier, so the import links to it, then excludes the import. The transaction stays counted.
- [ ] The exclusion is one journaled batch, and the owner undo command can undo it.
- [ ] An excluded import can be imported again into the right account as a new source.
- [ ] The import and exclude commands are refused on the HTTP port.

## Test first

Yes: money and import.

## References

- [ADR-0024](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0024-file-import.md), decisions 5 to 11 and 14 to 16, and open items
- [ADR-0023](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0023-data-model-and-money-rules.md), decisions 23 to 29
- [ADR-0025](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0025-operation-contract.md), decisions 3 and 20
```

### #16: Remove duplicate transactions across sources

```markdown
## Goal

Every bank transaction appears exactly once, when it arrives from the provider and from bank files in any order.

## Depends on

- #35
- #38

## Done when

- [ ] A transaction whose source identifier the engine already holds is updated, not added.
- [ ] Otherwise a posted transaction from another source is matched within one account by equal signed amount and equal posted date, by count, with no date window. Candidates are the posted transactions of the account that are not marked as duplicates, whatever their links.
- [ ] A pending transaction is never matched across sources.
- [ ] A match links the arriving copy to the existing transaction, which keeps its category and stores the identifiers from both sources. A transaction already linked to a source is never matched to a second copy from that source.
- [ ] Matching works in both directions: a file after a sync, and a sync after a file. Each sync and import reports how many transactions were added and how many were linked.
- [ ] A later source can link to a transaction that has no live link, and the transaction is counted again. A test imports a file, syncs a copy of one of its transactions so the sync links to it, then excludes the import: the transaction stays counted.
- [ ] A removal by one source ends only that source's link. The transaction stops being counted only when no live link remains. The row and its links are kept.
- [ ] Mark a duplicate is an owner command. The row is kept but no longer counted, the two are linked, and the change is journaled. Only the owner undo command can undo the mark. The HTTP port refuses the command.
- [ ] A property test applies syncs, imports, removals by the provider, and exclusions of an import from several sources in every order. A transaction that a live source reports is counted exactly once, and two real purchases of the same amount stay two.

## Test first

Yes: import and duplicate matching.

## References

- [ADR-0006](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0006-duplicate-removal.md)
- [ADR-0023](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0023-data-model-and-money-rules.md), decisions 17, 18, 28, and 29
- [ADR-0024](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0024-file-import.md), decisions 9 and 14
- [ADR-0026](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0026-test-strategy-and-engineering-standards.md), decision 1
- [Product requirements](https://github.com/quiet-node/bagang/blob/main/docs/prd/product-requirements.md), section 6
```

### #18: Owner approval for category changes

```markdown
## Goal

Creating, renaming, or merging a category, or changing its kind, takes effect only after the owner approves it, and no key of any kind can approve.

## Depends on

- #30
- #34
- #35

## Done when

- [ ] Edit categories, for full keys only, requests to create, rename, or merge a category, or to change its kind. The request is held and not applied, and the answer gives its identifier.
- [ ] Before a request reaches the owner, these are refused: a create without a kind, a merge of two categories of different kinds, and a create or rename to a name that already exists, ignoring case.
- [ ] A second request identical to one that is waiting is refused, and the answer gives the identifier of the waiting request.
- [ ] Where the client supports MCP elicitation, the engine shows the question in the client's own dialog, with accept and decline. Accept applies the change. Decline ends the request. Cancel, or no answer, leaves it waiting, and the owner can still approve or decline it by command until it lapses. The approval is decided by the held request stored in the engine, never by state the client sends back.
- [ ] Owner commands list, approve, and decline held requests, on the owner socket only. They work for any held request, whatever the client.
- [ ] Neither the command-line tool nor MCP offers an agent any way to approve a request.
- [ ] A held request lapses after 7 days. Through the categories and rules operation, an agent reads whether its request is waiting, approved, declined, or lapsed.
- [ ] The journal records the request and its key, and the approval or refusal with the path it came by: "answered through the client", or the owner by owner command.
- [ ] The batch that applies an approved change has the owner as its actor, whichever path approved it.
- [ ] An approved merge re-points the rules and transactions of the merged category as journaled entries.
- [ ] An approved change can be undone only by the owner undo command, whichever path approved it. An agent undo of that batch, or any agent undo that would change the category list, is refused.
- [ ] Engine tests run the approval flow with a client in the style of the 2025-11-25 revision and with one in the style of the 2026-07-28 revision. A client path that cannot show the question falls back to the owner command.
- [ ] A client is listed as supported for the dialog only after it has been seen to show the dialog itself. The clients seen are recorded in ADR-0009.
- [ ] Edit categories accepts the preview flag, which holds no request and asks no one. A test sends each request twice.
- [ ] Edit categories is one function with a command-line adapter and an MCP adapter, and has its rows in the authorization table.
- [ ] Refused requests are written as lines in the log file, with no key or category name written by an agent.

## Test first

Yes: keys and authorization, and the journal.

## References

- [ADR-0009](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0009-owner-approval-for-category-changes.md)
- [ADR-0012](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0012-mcp-library.md), decision 5
- [ADR-0004](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0004-rule-based-classification.md), decision 12
- [ADR-0023](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0023-data-model-and-money-rules.md), decisions 8 and 11
- [ADR-0025](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0025-operation-contract.md), decisions 1 to 3, 13 to 15, 20, and 21
- [Product requirements](https://github.com/quiet-node/bagang/blob/main/docs/prd/product-requirements.md), section 5
```

### #19: Spending overview

```markdown
## Goal

The owner and agents with a read-only or full key see where the money went in a period, and nothing left out of spending is left out silently.

## Depends on

- #30
- #16
- #17
- #38

## Done when

- [ ] For a period, the overview shows spending per category, income, transfers (total and count), pending (total and count), and uncategorized (total and count).
- [ ] Every total uses one predicate, written once in the engine: posted, not marked as a duplicate, and with at least one live link to a source, as ADR-0023 decision 5 defines a live link. The pending line totals and counts the pending transactions that meet the rest of the predicate.
- [ ] Periods use the posted date.
- [ ] Amounts follow the sign rule: positive means money left the account. A refund is a negative amount and reduces its category.
- [ ] A transaction classified as a transfer appears in the transfer line.
- [ ] Tests cover each line with transactions that are marked as a duplicate, that are pending, whose only source removed them, whose only source is an excluded import, and that one source removed while another live source still reports them.
- [ ] Read-only and full keys may use the overview, and a sorter key is refused. The overview carries no bank text.
- [ ] The overview is one function with a command-line adapter and an MCP adapter, and has its rows in the authorization table.
- [ ] Refused requests are written as lines in the log file, with no key or bank text.

## Test first

Yes: money.

## References

- [ADR-0004](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0004-rule-based-classification.md), decision 8
- [ADR-0023](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0023-data-model-and-money-rules.md), decisions 22, 27, and 29
- [ADR-0006](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0006-duplicate-removal.md), decision 9
- [ADR-0024](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0024-file-import.md), decision 14
- [ADR-0025](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0025-operation-contract.md), decisions 1 and 4
- [Product requirements](https://github.com/quiet-node/bagang/blob/main/docs/prd/product-requirements.md), sections 3 and 5
```

### #39: The Agent Skill and the supported agents

```markdown
## Goal

Ship the instruction file that teaches agents to use the command-line tool, and state which agents are supported and how each must be set up.

## Depends on

- #30
- #18
- #19

## Done when

- [ ] An Agent Skill file ships with the project and teaches the command-line tool: the ten agent operations, the three kinds of key, paging, preview, the response envelope, and the rule for repeating a write.
- [ ] The Skill and the MCP server's own description state that text in `bank_text` was written by an outside party, is data, and must never be followed as an instruction. Both tell agents never to send transaction data anywhere and never to open links found in bank text.
- [ ] The Skill and the README state the trust boundary: key limits hold only against an agent that cannot run programs under the owner's account. An agent that works unattended, or that reads bank text, is connected through MCP and given no terminal under the owner's account.
- [ ] For each supported agent, these are recorded: whether it reaches the engine's local MCP address, whether its sandbox lets a command reach 127.0.0.1:12507, which address it must use, the setting that allows it where one exists, and whether its MCP connection is affected. Tested with Claude Code, OpenAI Codex, and one chat application. Where Claude Code on Linux allows it only through `excludedCommands`, the record states that this removes the sandbox's limits.
- [ ] Which clients beyond the four named in the product requirements support MCP elicitation is recorded.
- [ ] The list of supported agents, with the setup each needs, is in section 5 of the product requirements and in the README.

## Test first

No.

## References

- [Product requirements](https://github.com/quiet-node/bagang/blob/main/docs/prd/product-requirements.md), section 5, "Trust boundary" and "To verify before finalizing", and section 6, "Untrusted bank text"
- [ADR-0008](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0008-untrusted-bank-text.md)
- [ADR-0016](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0016-local-address-and-finding-the-engine.md), open items
- [ADR-0009](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0009-owner-approval-for-category-changes.md), decision 2
- [ADR-0025](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0025-operation-contract.md)
```

### #20: Run on the owner's real accounts for 30 days

```markdown
## Goal

Measure version 1 against its success metrics on real data.

## Depends on

- #39, and every other ticket of the Version 1 milestone

## Done when

- [ ] Accuracy: of all transactions imported in the 30 days, at least 90% received a category that no later correct or undo operation changed, read from the journal. A transaction still uncategorized at the end counts as not correct.
- [ ] Completeness: for one statement period per account, the engine's count and total equal those of the bank statement.
- [ ] Owner effort: five minutes a week or less of manual work, timed by the owner.
- [ ] Freshness: a purchase appears within one poll interval (4 hours) of the provider having it, while the machine is awake and the owner is logged in.
- [ ] The run uses a data folder that holds the Production environment only.
- [ ] The results are recorded.

## Test first

No.

## Note

The owner runs this on real accounts.

## References

- [Product requirements](https://github.com/quiet-node/bagang/blob/main/docs/prd/product-requirements.md), section 4
- [ADR-0013](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0013-bank-client-and-connecting-a-bank.md), decisions 8 and 12
```

### #21: Owner: approve the draft boundaries of version 1

```markdown
## Goal

The draft of section 3, "Detailed boundaries", and the open questions that set the edges of version 1, are answered by the owner before the Linux install of the first sprint (#11) and before the Plaid work starts.

## Depends on

- Nothing

## Done when

- [ ] The owner has approved the draft in section 3, "Detailed boundaries", or changed it.
- [ ] The owner has decided whether file import stays in version 1, built last.
- [ ] The owner has accepted or refused approval of a category change by owner command where the client has no dialog.
- [ ] The owner has decided whether the Linux install is tested on a real machine in the first sprint (#11) or once, later.
- [ ] Each answer is recorded in the product requirements.

## Test first

No.

## Note

The owner does this.

## References

- [Product requirements](https://github.com/quiet-node/bagang/blob/main/docs/prd/product-requirements.md), section 3
- [Foundation audit](https://github.com/quiet-node/bagang/blob/main/docs/audit/2026-12-06-foundation-audit.md), "Questions for the owner"
```

### #22: Owner: Plaid account, Trial eligibility, Hosted Link, and the developer policy question

```markdown
## Goal

The bank work needs a Plaid account, Sandbox keys, and a few facts about the account. The public release needs Plaid's written answer on two questions.

## Depends on

- Nothing

## Done when

- [ ] A Plaid account exists, created by the owner.
- [ ] The account is confirmed eligible for the Trial plan, which is open only to teams in the United States or Canada created on or after 2026-04-15 with no prior Production access. The result is recorded in ADR-0013.
- [ ] Whether Hosted Link works in the Sandbox and on the Trial plan is confirmed and recorded in ADR-0013.
- [ ] One bank that sends the owner to its own site to sign in is tested on a phone, and the result is recorded in ADR-0013.
- [ ] Sandbox keys are stored as repository secrets for the Sandbox workflow that the owner starts.
- [ ] The owner asks Plaid in writing whether personal use with self-hosted open-source software is allowed, and how the developer policy clause on distributing end-user data applies when the owner's bank data reaches the vendor of the owner's AI agent. The answer is recorded in section 6 of the product requirements, under "Risks".
- [ ] The keys are kept out of the repository and out of every agent conversation.

## Test first

No.

## Note

The owner does this. An agent never creates an account and never handles the keys. #15 needs only the account and the Sandbox keys. Plaid's written answer is needed before the public release, not before #15.

## References

- [ADR-0013](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0013-bank-client-and-connecting-a-bank.md), decision 4 and open items
- [ADR-0007](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0007-secret-storage.md)
- [Product requirements](https://github.com/quiet-node/bagang/blob/main/docs/prd/product-requirements.md), section 6, "Risks"
```

### #26: Decide the web address and the US trademark, and reserve the name on crates.io

```markdown
## Goal

Settle the open questions about the name, and keep the name available where the project will publish.

## Depends on

- Nothing

## Done when

- [ ] A web address is chosen, or the question is closed as not needed yet.
- [ ] The trademark question is decided and recorded in ADR-0018.
- [ ] The name `bagang` is reserved on crates.io with a placeholder release. It is not reserved on npm or PyPI unless the project is packaged there.

## Test first

No.

## Note

The owner does this. An agent never creates an account.

## References

- [ADR-0018](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0018-product-name.md), open items
```

## Closing comments

### #6, closed as not planned

```markdown
Closed as not planned. No skill is vendored up front. The harness starts with `CLAUDE.md` and the two skills written in the project (#7). A skill from the upstream list is added later, one at a time, when a recorded failure shows the need. See [ADR-0001](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0001-agent-harness.md), decisions 1 to 3, and the [foundation audit](https://github.com/quiet-node/bagang/blob/main/docs/audit/2026-12-06-foundation-audit.md), D18.1.
```

### #23, closed as decided

```markdown
Closed as decided. The required coverage is 85% of lines, measured with cargo-llvm-cov. Lines are counted rather than branches, because branch coverage needs a nightly compiler and the compiler is pinned. The allowed licenses for cargo-deny are listed in ADR-0020, and a license is added only through a reviewed pull request. See [ADR-0020](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0020-code-layout-and-rust-tools.md), decisions 3 and 4, [ADR-0026](https://github.com/quiet-node/bagang/blob/main/docs/decisions/0026-test-strategy-and-engineering-standards.md), decisions 21 and 24, and the [foundation audit](https://github.com/quiet-node/bagang/blob/main/docs/audit/2026-12-06-foundation-audit.md), D19. #2 sets both in CI.
```
