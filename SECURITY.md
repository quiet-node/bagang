# Security policy

## Reporting a vulnerability

The repository is private until the project is ready to be open sourced ([ADR-0019](docs/decisions/0019-license-and-repository.md)). GitHub's private vulnerability reporting is switched on when the repository is made public. From then on, report a vulnerability privately through it. Never report a vulnerability in a public issue, a pull request, or a discussion.

Include:

- What the problem is and which part of the design or code it affects.
- The steps to reproduce it, or the reasoning that shows it.
- What an attacker could do with it.
- The version or commit you looked at.

Never include real financial data, bank credentials, keys, tokens, or other secrets in a report. Use made-up data that shows the same problem.

## Supported versions

No code is released yet, so no version is supported yet. Today the repository holds the design documents, an empty Rust package, and CI. A report about the design is welcome.

## Known limits

The project states its known limits openly. They are listed under "Risks accepted for version 1" in the [foundation audit](docs/audit/2026-12-06-foundation-audit.md#risks-accepted-for-version-1). While the repository is private, GitHub requires no approval, and the merge rules are guidance ([ADR-0021](docs/decisions/0021-gates-and-harness-build-order.md) decisions 21 and 22). The most important one: an agent that can run programs under the owner's account has the owner's power, and no key limits it. A report that restates one of these limits is not a new finding.
