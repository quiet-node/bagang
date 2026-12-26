# Security policy

## Reporting a vulnerability

Report a vulnerability privately through GitHub's private vulnerability reporting: the **Report a vulnerability** button on the repository's Security tab ([ADR-0019](docs/decisions/0019-license-and-repository.md)). Never report a vulnerability in a public issue, a pull request, or a discussion.

Include:

- What the problem is and which part of the design or code it affects.
- The steps to reproduce it, or the reasoning that shows it.
- What an attacker could do with it.
- The version or commit you looked at.

Never include real financial data, bank credentials, keys, tokens, or other secrets in a report. Use made-up data that shows the same problem.

## Supported versions

Releases below 1.0.0 are pre-releases. A security fix goes into the default branch and reaches you with the next release ([ADR-0022](docs/decisions/0022-release-pipeline.md) decision 10), so only the newest release has every fix, and an older one gets none of its own. A report about the design is welcome too.

## Known limits

The project states its known limits openly. They are listed under "Risks accepted for version 1" in the [foundation audit](docs/audit/2026-12-06-foundation-audit.md#risks-accepted-for-version-1). Until the going-public checklist of ADR-0019 decision 7 is done, GitHub requires no approval, and the merge rules not yet in the ruleset are guidance ([ADR-0021](docs/decisions/0021-gates-and-harness-build-order.md) decisions 21 and 22). The most important one: an agent that can run programs under the owner's account has the owner's power, and no key limits it. A report that restates one of these limits is not a new finding.
