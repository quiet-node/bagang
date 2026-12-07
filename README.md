# Bagang

A budgeting engine built for AI agents: safe, private, and light.

Bagang is self-hosted and licensed under AGPL-3.0. Each owner runs their own engine and database on their own machine. Agents sort bank transactions into categories through a command-line tool or MCP, every change an agent makes is recorded and can be undone, and each agent holds its own key with its own limits. The engine enforces those limits for agents that cannot run programs under the owner's account; an agent that can run programs under the owner's account has the owner's power, and no key limits it.

The name comes from the three-span bag in the Vietnamese folk tale of the starfruit tree: a limit set before the gold is touched.

## Status

The design has been reviewed and corrected ([foundation audit](docs/audit/2026-12-06-foundation-audit.md)). No product code exists yet: the repository holds the design documents, an empty Rust package, and CI. Nothing here can be installed or run. The repository is public so the design can be read; nothing is released yet ([ADR-0019](docs/decisions/0019-license-and-repository.md)).

## Documents

- [Product requirements](docs/prd/product-requirements.md): vision, scope, success metrics, operations, architecture, and roadmap.
- [Decision records](docs/decisions/): one record for each design decision, with the facts checked, the alternatives, and the open items.

## Contributing

Outside contributions are not accepted yet. See [CONTRIBUTING.md](CONTRIBUTING.md).

## License

[AGPL-3.0](LICENSE).

Ruleset proof: this line is never merged.
