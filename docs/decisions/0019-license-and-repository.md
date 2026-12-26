# ADR-0019: License and repository: AGPL-3.0, public since 2026-12-07

- **Status:** Accepted
- **Date:** 2026-12-06
- **Amended:** 2026-12-06, secret scanning and push protection are switched on, the limit of a sign-off for contributions, the repository's account ([foundation audit](../audit/2026-12-06-foundation-audit.md))
- **Amended:** 2026-12-07, the owner decides to make the repository public now; the separate identity moves to the last step of the checklist, so the ruleset first requires the pull request and the check, and the approval follows once the identity exists (decisions 3 and 7)
- **Amended:** 2026-12-06, the repository is private until the project is open sourced, so the binding merge gate is deferred and the merge rules are guidance until then
- **Amended:** 2026-12-08, the repository is public: secret scanning, push protection, and private vulnerability reporting are on, and the ruleset binds the merge gate (decision 6 and Consequences) (readiness audit, findings DEP-03 and F2)
- **Amended:** 2026-12-08, the owner replaces Homebrew with an install script in this repository ([ADR-0022](0022-release-pipeline.md) decision 1, #11) (open items)
- **Amended:** 2026-12-26, a merge needs two checks of the project's own CI, `required` and `fail before pass` (Consequences; [ADR-0021](0021-gates-and-harness-build-order.md) decision 7, #446)

## Context

The product is open source and self-hosted, and a paid hosted option is on the roadmap ([product requirements](../prd/product-requirements.md)). This record settles the license, who holds the copyright, whether the repository is public or private while version 1 is built, and what is done before it is made public. The merge gates of the harness ([ADR-0001](0001-agent-harness.md)) depend on the third question.

The following was checked on 2026-12-05 and 2026-12-06. It is a reading of licenses and documentation, not a lawyer's opinion.

- **Self-hosted services with a paid hosted plan use AGPL-3.0.** The license files of Firefly III, Immich, Vaultwarden, Plausible, and Grafana are AGPL-3.0.
- **Tools without a hosted business use permissive licenses.** Actual Budget, Ollama, Atuin, and PocketBase use MIT. Home Assistant and Litestream use Apache-2.0.
- **License changes went from permissive to protective.** Elastic, MongoDB, HashiCorp, and Sentry each moved to a more restrictive license and named hosted offerings by others as the reason. Grafana moved from Apache-2.0 to AGPL-3.0 in 2021 and wrote that it "strikes the right balance". Redis added AGPL-3.0 as a license in 2025.
- **A release cannot be withdrawn.** Code published under a permissive license stays available under it. A project can tighten only its later versions.
- **AGPL-3.0 places no condition on private use.** Section 2 states: "You may make, run and propagate covered works that you do not convey, without conditions". Section 13 applies to a modified version that users interact with over a network: its operator must offer them the source.
- **Permissively licensed packages can be combined with it.** The Apache Software Foundation states that "Apache 2 software can therefore be included in GPLv3 projects". The license of each package the engine depends on has not been read one by one; decision 5 makes that a check in CI.
- **GitHub's branch rules are free only on public repositories.** GitHub's documentation, checked on 2026-12-06, states: "Rulesets are available in public repositories with GitHub Free and GitHub Free for organizations". In a private repository they need a paid plan. Free secret scanning and push protection are for public repositories, and private vulnerability reporting is offered for public repositories.
- **No strong study links license type to adoption.** The published studies are correlational and their results are mixed.

## Decision

1. **The license is AGPL-3.0.** The `LICENSE` file is part of the first commit.
2. **The copyright is held by the owner of the project.**
3. **The repository is public, made so on 2026-12-07 by the owner's decision, by the checklist in decision 7.** It lives under the `quiet-node` account ([ADR-0018](0018-product-name.md)), which stays on GitHub's Free plan. Only the owner and the AI agents the owner runs work on it. Until the checklist is done, the parts of the binding merge gate of [ADR-0021](0021-gates-and-harness-build-order.md) that it has not switched on are deferred, and the merge rules are guidance in `CLAUDE.md`. It was private first, until the project was ready to be open sourced; the owner made it public when the included CI allowance of a private repository ran out in two days ([ADR-0026](0026-test-strategy-and-engineering-standards.md) decision 27).
4. **No outside contribution is accepted yet.** A contribution from another person would add a second copyright holder. The terms under which contributions are taken are decided first.
5. **The license of every dependency is checked in CI** against a list of allowed licenses ([ADR-0020](0020-code-layout-and-rust-tools.md)).
6. **The owner switches on secret scanning, push protection, and private vulnerability reporting** for the repository. `SECURITY.md` says how to report. All three are on since the repository went public, by step 4 of the checklist in decision 7 (checked on 2026-12-08).
7. **The going-public checklist.** The owner does each step, in this order.
   1. Before the repository is made public: search the whole history for secrets, and remove any secret that is found. Done on 2026-12-07: every commit of every branch and pull request, and every issue, pull request, and comment, held no secret and no real financial data.
   2. Before the repository is made public: confirm that `CONTRIBUTING.md` and `SECURITY.md` are true for a public repository.
   3. Once the repository is public: switch on the ruleset on the default branch, with the settings of ADR-0021 decisions 5 to 7, and the ruleset on version tags (decision 16). Prove the first with a pull request that fails the check, and with the test in ADR-0021's open items of whether an empty bypass list binds the owner. Done on 2026-12-07 (#71).
   4. Once the repository is public: switch on secret scanning, push protection, and private vulnerability reporting. Done; all three checked on 2026-12-08.
   5. Once the repository is public: add the artifact attestation to the release workflow ([ADR-0022](0022-release-pipeline.md) decision 4).
   6. Last: create the separate identity for agents ([ADR-0021](0021-gates-and-harness-build-order.md) decision 9), proven with one pull request that it opens and the owner approves. Then add the approval of ADR-0021 decision 8 to the ruleset, and prove it with an attempt by the author to approve a pull request. The checklist is done.

## Alternatives considered

- **A public repository from the first commit.** This was decision 3 until 2026-12-06. It gave the free rulesets that make the merge gate bind every actor, and free secret scanning and push protection. The owner chose to open source the project only when it is ready. The cost is that, while the repository is private, nothing on GitHub's side enforces the merge rules: they are guidance, backed by the local gates and the CI check.
- **MIT or Apache-2.0.** Anyone could offer the engine as a paid service without publishing changes. Every project in the context that began this way and built a hosted business changed its license later, and its earlier releases stayed permissive.
- **A source-available license, such as the Business Source License or the Functional Source License.** It protects a hosted business more strongly. It is not an open-source license, and the product is described as open source.
- **MPL-2.0.** It covers changed files only and has no condition for network use, so it does not address a hosted copy.
- **A private repository on a paid plan.** It would keep the rulesets while private, for a recurring cost. The account stays on the Free plan.

## Consequences

- An owner who runs the engine for themselves, changed or unchanged, has no obligation under the license.
- A company that offers a changed engine as a service must publish its changes.
- Some companies forbid AGPL software. They will not adopt the engine.
- Every commit becomes public when the repository does, including early and unfinished work. Secrets and the owner's data never enter the repository. The history search in decision 7 was the check before the repository was published, and secret scanning and push protection check every push since.
- Since 2026-12-07 the ruleset requires a pull request and the green check `required` for every change to the default branch, since 2026-12-26 also the green check `fail before pass`, and it binds the owner as well. Until the checklist is done, the owner's approval is deferred, the review round and the owner's trial are guidance, and the local gates bind only an agent running under this project's settings ([ADR-0021](0021-gates-and-harness-build-order.md) decisions 21 and 22).
- The owner can offer the hosted option and can license the code on other terms, as long as the owner holds all of the copyright, or holds the rights to license it through an agreement with each contributor.

## Open items

- The terms for outside contributions: a sign-off on each commit, or an agreement that grants the project rights to the contribution. Only an agreement that grants rights keeps the owner's ability to license the code on other terms. A sign-off alone does not.
- Whether code written by an AI agent affects the owner's copyright. This needs a lawyer.
