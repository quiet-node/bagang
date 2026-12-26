# ADR-0026: Test strategy and engineering standards

- **Status:** Accepted
- **Date:** 2026-12-06
- **Amended:** 2026-12-06, the repository is private until the project is open sourced, so the binding merge gate is deferred and the merge rules are guidance until then ([ADR-0019](0019-license-and-repository.md))
- **Amended:** 2026-12-06, pull request review added ([ADR-0027](0027-pull-request-review.md))
- **Amended:** 2026-12-06, property tests use proptest, and its saved failing cases are committed
- **Amended:** 2026-12-06, decision 12 points to where a test gets its folder and its port ([ADR-0017](0017-data-folder-backups-and-upgrades.md) decision 18)
- **Amended:** 2026-12-06, the open item on CI minutes closed by decision 27: CI stops when the monthly allowance is spent, and a local record stands in for the green check until CI runs again, only for a pull request that changes no product code, only on a head commit where GitHub refused every CI run, with every recorded command exiting 0 and a link to the refused run; CI runs on every pull request and on every push to the default branch; the local run covers every job but `required`, with the pinned tool versions; if the run on the default branch is red when CI runs again, the next merge is the pull request that makes it green; decision 25 item 4 accepts that stand-in for a pull request that changes no product code, and item 6 runs a review with no product code once CI is green or its recorded stand-in exists
- **Amended:** 2026-12-06, the open item on the Linux and macOS minutes of one full CI run closed by decision 28, measured by ticket #8
- **Amended:** 2026-12-06, CI refuses a documentation test that rustdoc reports as ignored (decision 20, ticket #8)
- **Amended:** 2026-12-07, decision 28 measured again after the tests of the local hooks joined the tests job: 1 or 2 macOS minutes a run, budgeted at 2, about 72 runs a month
- **Amended:** 2026-12-08, decisions 27 and 28: the repository is public since 2026-12-07, standard GitHub-hosted runners are free in a public repository, and the ruleset requires the green check, so the allowance and the local record apply only if the repository is private again (ticket #5)
- **Amended:** 2026-12-08, by the owner's decision in chat to switch to milestone trials: only the pull request that closes a milestone ticket waits for the owner's trial ([ADR-0021](0021-gates-and-harness-build-order.md) decision 12), in the Context, decision 25 items 2, 5, and 6, decision 26, and the Consequences
- **Amended:** 2026-12-22, by the owner's decision in chat on that date, no macOS test runs on a pull request: the required check runs the tests on Linux only, the macOS tests run each night on the default branch and in the release workflow, and they return to the required check before work with a real bank starts (decisions 22 and 25, Consequences; decision 28 describes the runs before this date) (#346)
- **Amended:** 2026-12-23, by the owner's decision in chat on that date, the live Plaid Sandbox workflow stays started by hand, by the owner or the agent that leads the work, before every release and after a merge that changes the bank client, sign-in or sync; a failed run stops the release, and whoever starts the run reads the result (decision 11) (#386)
- **Amended:** 2026-12-21, a skipped money check cites an open `money-loss` ticket, and no release while one is open (decision 29, ticket #214)
- **Amended:** 2026-12-21, decision 30: a new storage operation that reads or writes a variable number of rows gets a scaling test (ticket #219)
- **Amended:** 2026-12-25, by the owner's decision in chat on that date, the open tickets #311, #432 and #436 do not stop a release (decision 29) (#438)
- **Amended:** 2026-12-26, by the owner's decision in chat on that date, the open tickets #454 and #462 do not stop a release either (decision 29) (#460)

## Context

The engine holds a person's financial history, and agents write its code. A defect in money handling, the journal, or authorization can lose data or let an agent do what its key forbids, and review alone does not catch such defects ([ADR-0021](0021-gates-and-harness-build-order.md)). The rules therefore have to be tests that fail and standards that a lint or the required check enforces.

The lifecycle of a change is set in ADR-0021: the change is built first with fast checks, the owner tries it when it closes a milestone ticket, and tests and coverage are then added to the same pull request. This record sets which tests are required, which areas are written test first, the standards for the code, the CI machines, the coverage level, and when a pull request is done.

## Decision

### Required tests

A property test states a rule that must always hold and checks it against many generated inputs, not a few chosen examples. Property tests use proptest, a dev-dependency (checked on crates.io on 2026-12-06: version 1.12.0, released 2026-10-10, MIT OR Apache-2.0). The failing cases it saves under `proptest-regressions/` are committed, so every later run replays them.

1. **Duplicate matching.** A property test applies syncs, imports, removals by the provider, and exclusions of an import from several sources in every order. A transaction that a live source reports is counted exactly once, and two real purchases of the same amount stay two ([ADR-0006](0006-duplicate-removal.md), [ADR-0023](0023-data-model-and-money-rules.md) decision 5).
2. **Undo.** A property test applies a batch and then undoes it, and the state equals the state before the batch ([ADR-0003](0003-change-journal-and-undo.md)).
3. **Journal.** A property test checks that every change has its journal entry, written in the same transaction as the change.
4. **Amount parsing.** A property test checks that decimal text becomes the exact count of cents with no floating point, and that an amount with more than two decimal places is refused ([ADR-0023](0023-data-model-and-money-rules.md)).
5. **Text cleaning.** A property test checks that no invisible or control character survives cleaning, that text handed to agents is at most 200 characters, and that the stored text is unchanged ([ADR-0008](0008-untrusted-bank-text.md)).
6. **Authorization table.** One test holds a row for every operation and every kind of key, with the expected answer ([ADR-0025](0025-operation-contract.md)). It fails when an operation has no row.
7. **Upgrades.** Each release adds a database made by that version, from test data only. A test upgrades the stored database of every released version to the current schema ([ADR-0017](0017-data-folder-backups-and-upgrades.md)).
8. **Backup and restore.** A round trip backs up, changes the data, restores, and finds the data as it was at the backup.
9. **SQL.** Every SQL statement runs in a test against the real schema ([ADR-0011](0011-database-access.md)).
10. **Repeated writes.** A test calls each write twice. The second call changes nothing more and answers as its repeat rule says ([ADR-0025](0025-operation-contract.md)).
11. **Plaid client.** It is tested on every pull request against recorded responses. Calls to the live Sandbox are not part of the required check: they run in a separate workflow that the owner or the agent that leads the work starts by hand on the default branch, before every release and after a merge that changes the bank client, sign-in or sync. A failed run stops the release, and whoever starts the run reads the result ([ADR-0013](0013-bank-client-and-connecting-a-bank.md)).
12. **Tests never touch real data.** They use a temporary data folder and a port of their own. How a test gets them is set in [ADR-0017](0017-data-folder-backups-and-upgrades.md) decision 18.

The tests that these decisions require are listed in `.github/required-tests.txt`, one row for each test: the source file of the test binary that holds it, its full path (module path and function name), and the decision that requires it. CI fails, naming the test, when a listed test does not exist in the binary of that file. The registry is a harness path ([ADR-0021](0021-gates-and-harness-build-order.md) decision 15), so it never changes in the same pull request as product code: the pull request that changes product code adds the test, and a later pull request that changes harness paths alone adds the row and names the decision. A row is deleted or changed only in such a pull request, which gets the rules-weakening review.

### Areas always written test first

13. **These areas are written test first:** money; the journal and undo; keys and authorization; upgrades; backup and restore; import and duplicate matching; secrets. A change that touches one of them is written test first because of the list, not because of the agent's judgment. Any other change that is sensitive for security, can lose data, or is hard to reverse is also written test first ([ADR-0021](0021-gates-and-harness-build-order.md), decision 13).

### Standards

14. **SQL uses bound parameters only.** A value is never written into the text of a statement.
15. **No `unwrap` or `expect` outside tests.** A lint refuses them.
16. **Money goes through the one cents type.** It offers only checked arithmetic. The release profile keeps overflow checks on. Lints refuse floating-point arithmetic and lossy casts ([ADR-0023](0023-data-model-and-money-rules.md)).
17. **A panic ends the process** with a non-zero code, and the service manager restarts it ([ADR-0015](0015-packaging-and-running.md)). A server never runs on after a panic.
18. **Every error carries a stable code** that the response envelope returns ([ADR-0025](0025-operation-contract.md)).
19. **No log line holds a key, a token, bank text, or a category name written by an agent.** A transaction is named by its identifier.
20. **An `allow` attribute and an ignored test each need a written reason.** Built-in lints enforce it. No lint checks an ignored documentation test, so CI refuses a documentation test that rustdoc reports as ignored; use `no_run` or `text`.
21. **Dependencies carry a license on the allowed list of [ADR-0020](0020-code-layout-and-rust-tools.md) decision 4.** cargo-deny enforces it from `deny.toml`, a harness path.

### CI machines

22. **The required check runs the tests on Linux. The macOS tests run each night and at a release.** macOS runs the full-flush path that Linux does not have ([ADR-0011](0011-database-access.md)). Since 2026-12-22, by the owner's decision in chat, no pull request runs a macOS job, because GitHub's macOS runners were often never assigned and the wait blocked every pull request. In its place, `nightly-macos.yml` runs the tests on the default branch each night and on demand, blocking no pull request, and the release workflow runs the tests on macOS at the tagged commit before it builds the macOS program, so no macOS program is released from a commit without a green macOS test run. The macOS tests return to the required check, on every pull request, before work with a real bank starts (ticket #351); a failure they show then is fixed at that point.
23. **The Linux ARM build runs at release** ([ADR-0022](0022-release-pipeline.md)).

### Coverage

24. **Coverage is at least 85% of lines.** It is measured with cargo-llvm-cov ([ADR-0020](0020-code-layout-and-rust-tools.md)) and enforced by the required check in CI, not during implementation.

### Definition of done for a pull request

25. **A pull request is done when all of these hold:**
    1. The implementation is complete, and the fast checks and the targeted tests for the new code pass.
    2. For a pull request that closes a milestone ticket ([ADR-0021](0021-gates-and-harness-build-order.md) decision 12), the owner has tried the change in a trial worktree at the head commit and confirmed that it works.
    3. The required tests for the areas it touches, and the coverage, are added to the same pull request.
    4. The required check passes (the tests run on Linux, decision 22), or, for a pull request that changes no product code, the recorded stand-in of decision 27 exists.
    5. The owner approves after the last push ([ADR-0021](0021-gates-and-harness-build-order.md), decisions 10 to 12). Deferred until the repository is public; until then, the merge rules of ADR-0021 decision 21 apply.
    6. A review round that ended clean is recorded on the pull request ([ADR-0027](0027-pull-request-review.md)). For product code the review runs after item 3, and also after item 2 for a pull request that closes a milestone ticket; for a pull request with no product code it runs once CI is green, or its recorded stand-in (decision 27) exists (ADR-0027 decision 13).
26. **A test-first area is the exception.** Its tests are written before its code and are in the pull request before the review runs and, for a milestone ticket, when the owner tries the change.

### CI allowance

27. **CI stops for the month when the included allowance is spent, and nothing is charged.** Since 2026-12-07 the repository is public, and GitHub's billing documentation, checked on 2026-12-08, says standard GitHub-hosted runners are free in a public repository, so the allowance and the local record below apply only if the repository is private again. While the ruleset of [ADR-0021](0021-gates-and-harness-build-order.md) decisions 5 to 7 requires the check, GitHub refuses a merge without it in any case. The account has a payment method, and its Actions budget is $0 with usage blocked, so CI stops once the monthly $12 of included usage is spent. CI runs on every pull request and on every push to the default branch, so the merged state is checked, and a cache saved on the default branch is restored by later pull requests. While GitHub blocks CI for the month, the agent that leads the work runs the `run:` commands of every job of `.github/workflows/ci.yml` except `required` (that job only combines the other results inside GitHub Actions), with the tool versions that `ci.yml` pins, locally on the head commit, on its own machine, and records the commands and their results in a pull request comment that names the full commit hash. That record stands in for the green check until CI runs again, only for a pull request that changes no product code ([ADR-0021](0021-gates-and-harness-build-order.md) decision 21). The record stands in only on a head commit where GitHub refused every CI run, so no CI job started; a CI run on that head whose jobs started and failed is never overridden, every recorded command must exit 0, and the comment links the run that GitHub refused. A pull request that changes product code waits until CI runs again, because the tests and coverage of product code are judged by CI alone. The review of [ADR-0027](0027-pull-request-review.md) is unchanged. When CI runs again, the agent that leads the work starts a run on the default branch with `gh workflow run ci.yml --ref main` before any other merge, and that run must be green; if that run is red, the next merge is the pull request that makes it green.
28. **One full CI run uses 7 Linux minutes and 1 or 2 macOS minutes, at most about $0.17.** Since 2026-12-22 a pull request run uses no macOS minute (decision 22); the figures below are the measurements before that date. First measured on 2026-12-06, at 1 macOS minute and about $0.10, from run [47638152053](https://github.com/quiet-node/bagang/actions/runs/47638152053) on commit `fd7025bc1534cd3f9be7109d7652dafac71be1a8` of ticket #8, a pull request run that restored the caches of clippy, the tests, and coverage from the default branch. The seven Linux jobs took 114 seconds in all: formatting 17, clippy 21, tests 18, cargo-deny 20, coverage 24, harness paths 11, and required 3. The macOS tests took 20 seconds. GitHub rounds the time of each job up to the whole minute, so each job counts as 1 minute. At the rates checked on 2026-12-06 ($0.006 a minute for Linux 2-core and $0.062 a minute for macOS), a run costs $0.042 on Linux and $0.062 on macOS, so the monthly $12 covers about 115 runs. Each merged pull request takes at least two: its own run and the run on the push to the default branch. The package has no dependencies yet, so these figures are a floor: the build and test jobs will take longer once dependencies and product code arrive. Since the repository is public, these runs draw nothing from the allowance (decision 27).

    Measured again on 2026-12-07 over the eleven CI runs from 2026-12-06 to 2026-12-07 whose head carries the tests of the local hooks, which #54 added to the tests job on Linux and macOS, among them run [47673754922](https://github.com/quiet-node/bagang/actions/runs/47673754922), the push of #54 to the default branch. The macOS tests took 37 to 67 seconds, so a run counts 1 or 2 macOS minutes; in the runs before #54 they took 17 to 31. In run 47673754922 the seven Linux jobs took 120 seconds in all (formatting 19, clippy 18, tests 32, cargo-deny 19, coverage 19, harness paths 10, required 3) and still count as 7 minutes. At the rates checked on 2026-12-06, a run costs $0.042 on Linux and $0.062 or $0.124 on macOS. Budgeted at 2 macOS minutes, $0.166 a run, the monthly $12 covers about 72 runs.

### A skipped money check

29. **A money check is skipped only for a known money bug, and the skip names its ticket.** The label `money-loss` marks a ticket for a purchase that is counted wrong, or money that is lost or doubled. An invariant test skips or weakens a check only through `exempt_until_fixed(issue, reason, applies)` in `src/testing.rs`, whose first argument is the number of that ticket written as an integer literal. The required check runs `.github/scripts/money_loss.py exemptions` (the job `money-loss-exemptions`), which reads every file git lists, tracked or new and not ignored, whatever its kind, its folder or the `cfg` it sits behind, so a file that `mod`, a `path` attribute or `include!` reaches is read however it is reached. It runs no cargo, no build script and no proc macro; the check script itself comes from the pull request and runs with a token that can only read the repository and its issues. The helper's own tests in `src/testing/tests.rs` cite numbers that name no ticket, so that file is left out only while its bytes match the digest the check holds, and a change to it fails until the check is revisited. In a Rust file it finds every call, also one wrapped onto the next line or named by its path, and fails when a cited issue is closed, does not exist, does not carry the label, or when a call has no integer literal; it also fails when the name is renamed with `as`, is named but not called outside a statement that starts with `use` and sits inside no macro call or macro definition, and the helper's definition, or appears inside a string or character literal. Any other file that names the helper fails, except the harness files that describe the check, because `include!` accepts a file of any name. The check fails closed: a Rust file that is not UTF-8, a file that cannot be read, or a git failure stops it. An identifier pasted together at build time is out of reach of a read-only scan, so a build script (`build.rs` in any letter case, or one a `[package]` or `[project]` table names), a proc macro crate, or a dependency on a known crate that pastes identifiers together (`paste`, `pastey`, `concat-idents`) anywhere in the repository fails the check until the check is revisited. The check exists to catch a skip made by mistake, and it does not stop a skip hidden on purpose: a macro that builds the call, a proc macro of a dependency, or a build script declared in a way the check does not know. Review covers those, and a test that is removed outright; cargo-deny keeps every dependency to crates.io, with a known license and no open advisory. The release workflow runs `money_loss.py open` before any build (the job `money-loss`) and fails, naming each issue, while any issue with the label is open, so a release never ships with a known money bug ([ADR-0022](0022-release-pipeline.md)), except the tickets that `ACCEPTED_FOR_RELEASE` in that script names, by two decisions of the owner in chat: since 2026-12-25 #311, #432 and #436, because the work on removing a bank and connecting it again comes after the first real bank; and since 2026-12-26 #454 and #462, because a counting bug that the first bank cannot reach is fixed right after that bank, and both need an imported file, which version 0.0.3 refuses ([#324](https://github.com/quiet-node/bagang/issues/324)). They keep the label, and a new exception needs a reviewed pull request that changes the script. Who may remove the label is an open owner decision. Ticket #214.

### Scaling tests

30. **A new storage operation that reads or writes a variable number of rows gets a scaling test.** It runs the operation on real SQLite at N and at 10N rows, counts SQLite virtual machine steps with `Connection::progress_handler`, and asserts that the count at 10N is under 25 times the count at N (linear work grows 10 times, quadratic 100 times). It reads no clock, so it cannot flake on a shared runner. The scaling tests live in `src/storage/scaling_tests.rs`. They run in the advisory CI job `scaling` (the check `scaling tests (advisory, ubuntu-latest)`; since 2026-12-22 the advisory scaling job no longer runs on macOS) (`cargo test -- --ignored`), outside the required check. They become part of the required check by a later harness pull request, after the step ratios stay identical across runs for 3 days and one runner image update, and a product pull request then removes their `#[ignore]`.

## Alternatives considered

- **Branch coverage.** It needs a nightly compiler, and the compiler is pinned ([ADR-0020](0020-code-layout-and-rust-tools.md)).
- **Every change written test first.** It spends test work on changes the owner may reject when trying them. Test first is kept for the areas where a defect loses data or breaks authorization.
- **An agent decides which change is delicate.** The agent that writes the change would also decide how strictly it is tested. A fixed list does not depend on that judgment.
- **Catching a panic and running on.** A panic on the writer thread would leave a server that answers and cannot save.
- **The live Sandbox in the required check.** It needs keys held as repository secrets on every pull request, and a failure at Plaid would block merges.
- **A custom check for weakened gates.** Built-in lints cover an `allow` attribute and an ignored test with no code of the project's own, and rustdoc's own report covers an ignored documentation test.

## Consequences

- The upgrade test grows by one stored database with each release.
- Recorded Plaid responses can fall behind Plaid's real answers. The Sandbox workflow is how the owner finds out.
- A pull request can fail the required check on coverage until its tests are added. That is expected while the change is built with fast checks.
- The required check waits for the Linux machine only. A fault that only macOS shows is found by the nightly run or by the release, not by the pull request, until decision 22 switches the macOS tests back on.

## Open items

- None.
