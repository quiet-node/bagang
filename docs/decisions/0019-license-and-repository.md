# ADR-0019: License and repository: AGPL-3.0, public from the first commit

- **Status:** Accepted
- **Date:** 2026-12-06
- **Amended:** 2026-12-06, secret scanning and push protection are switched on, the limit of a sign-off for contributions, the repository's account ([foundation audit](../audit/2026-12-06-foundation-audit.md))

## Context

The product is open source and self-hosted, and a paid hosted option is on the roadmap ([product requirements](../prd/product-requirements.md)). This record settles the license, who holds the copyright, and whether the repository is public or private while version 1 is built. The merge gates of the harness ([ADR-0001](0001-agent-harness.md)) depend on the second question.

The following was checked on 2026-12-05 and 2026-12-06. It is a reading of licenses and documentation, not a lawyer's opinion.

- **Self-hosted services with a paid hosted plan use AGPL-3.0.** The license files of Firefly III, Immich, Vaultwarden, Plausible, and Grafana are AGPL-3.0.
- **Tools without a hosted business use permissive licenses.** Actual Budget, Ollama, Atuin, and PocketBase use MIT. Home Assistant and Litestream use Apache-2.0.
- **License changes went from permissive to protective.** Elastic, MongoDB, HashiCorp, and Sentry each moved to a more restrictive license and named hosted offerings by others as the reason. Grafana moved from Apache-2.0 to AGPL-3.0 in 2021 and wrote that it "strikes the right balance". Redis added AGPL-3.0 as a license in 2025.
- **A release cannot be withdrawn.** Code published under a permissive license stays available under it. A project can tighten only its later versions.
- **AGPL-3.0 places no condition on private use.** Section 2 states: "You may make, run and propagate covered works that you do not convey, without conditions". Section 13 applies to a modified version that users interact with over a network: its operator must offer them the source.
- **Permissively licensed packages can be combined with it.** The Apache Software Foundation states that "Apache 2 software can therefore be included in GPLv3 projects". The license of each package the engine depends on has not been read one by one; decision 5 makes that a check in CI.
- **GitHub's branch rules are free only on public repositories.** GitHub's documentation states: "Rulesets are available in public repositories with GitHub Free". A private repository on the free plan has none. Secret scanning is also free on public repositories.
- **No strong study links license type to adoption.** The published studies are correlational and their results are mixed.

## Decision

1. **The license is AGPL-3.0.** The `LICENSE` file is part of the first commit.
2. **The copyright is held by the owner of the project.**
3. **The repository is public from the first commit.** It lives under the `quiet-node` account ([ADR-0018](0018-product-name.md)).
4. **No outside contribution is accepted yet.** A contribution from another person would add a second copyright holder. The terms under which contributions are taken are decided first.
5. **The license of every dependency is checked in CI** against a list of allowed licenses ([ADR-0020](0020-code-layout-and-rust-tools.md)).
6. **The owner switches on secret scanning, push protection, and private vulnerability reporting** for the repository. `SECURITY.md` says how to report.

## Alternatives considered

- **MIT or Apache-2.0.** Anyone could offer the engine as a paid service without publishing changes. Every project in the context that began this way and built a hosted business changed its license later, and its earlier releases stayed permissive.
- **A source-available license, such as the Business Source License or the Functional Source License.** It protects a hosted business more strongly. It is not an open-source license, and the product is described as open source.
- **MPL-2.0.** It covers changed files only and has no condition for network use, so it does not address a hosted copy.
- **A private repository until the first release.** The ruleset that binds agents to the merge gate would not be available, and the harness depends on it.
- **A private repository on a paid plan.** A recurring cost that buys only secrecy for code that is to be published anyway.

## Consequences

- An owner who runs the engine for themselves, changed or unchanged, has no obligation under the license.
- A company that offers a changed engine as a service must publish its changes.
- Some companies forbid AGPL software. They will not adopt the engine.
- Every commit is public, including early and unfinished work. Secrets and the owner's data never enter the repository; secret scanning and push protection, switched on by the owner, are a second check, not the first.
- The owner can offer the hosted option and can license the code on other terms, as long as the owner holds all of the copyright, or holds the rights to license it through an agreement with each contributor.

## Open items

- The terms for outside contributions: a sign-off on each commit, or an agreement that grants the project rights to the contribution. Only an agreement that grants rights keeps the owner's ability to license the code on other terms. A sign-off alone does not.
- Whether code written by an AI agent affects the owner's copyright. This needs a lawyer.
- Whether Homebrew's main list accepts AGPL-3.0 software. It matters only when the project applies there ([ADR-0022](0022-release-pipeline.md)).
