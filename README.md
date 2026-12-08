# Bagang

A budgeting engine built for AI agents: safe, private, and light.

Bagang is self-hosted and licensed under AGPL-3.0. Each owner runs their own engine and database on their own machine. Agents sort bank transactions into categories through a command-line tool or MCP, every change an agent makes is recorded and can be undone, and each agent holds its own key with its own limits. The engine enforces those limits for agents that cannot run programs under the owner's account; an agent that can run programs under the owner's account has the owner's power, and no key limits it.

The name comes from the three-span bag in the Vietnamese folk tale of the starfruit tree: a limit set before the gold is touched.

## Status

Bagang is in early development. The engine is partly built and not usable yet. There is no release and nothing to install ([ADR-0019](docs/decisions/0019-license-and-repository.md)).

**Do not connect a real bank account or use real financial data with this code.**

The design is in the documents below, and progress is tracked in the repository's issues.

## Documents

- [Product requirements](docs/prd/product-requirements.md): vision, scope, success metrics, operations, architecture, and roadmap.
- [Decision records](docs/decisions/): one record for each design decision, with the facts checked, the alternatives, and the open items.

## Contributing

Outside contributions are not accepted yet. See [CONTRIBUTING.md](CONTRIBUTING.md).

## License

[AGPL-3.0](LICENSE).
