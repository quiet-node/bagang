# Bagang

A budgeting engine built for AI agents: safe, private, and light.

Bagang is self-hosted and licensed under AGPL-3.0. Each owner runs their own engine and database on their own machine. Agents sort bank transactions into categories through a command-line tool or MCP, every change an agent makes is recorded and can be undone, and each agent holds its own key with its own limits. The engine enforces those limits for agents that cannot run programs under the owner's account; an agent that can run programs under the owner's account has the owner's power, and no key limits it.

The name comes from the three-span bag in the Vietnamese folk tale of the starfruit tree: a limit set before the gold is touched.

## Status

Bagang is in early development. The engine is partly built and not usable yet. Early releases, below 1.0.0, are published as pre-releases to test installing and upgrading ([ADR-0022](docs/decisions/0022-release-pipeline.md)).

**Do not connect a real bank account or use real financial data with this code.**

The design is in the documents below, and progress is tracked in the repository's issues.

## Install

Bagang runs on Apple Silicon Macs and on Linux (x86_64 and arm64, glibc 2.34 or later, with systemd). Install it under your own account, with no `sudo`:

```bash
curl -fsSL https://raw.githubusercontent.com/quiet-node/bagang/main/install.sh | sh
```

The script installs the newest release as `~/.local/bin/bagang`, after checking the download against its `.sha256` file, and starts the server as a launch agent on macOS or a systemd user unit on Linux. To install a given version, add it: `sh -s -- v0.0.1`. Check the server with `bagang status`.

On Linux, the server stops at your last logout unless lingering is on:

```bash
loginctl enable-linger "$USER"
```

### Upgrade

Run the install command again. It replaces the program and leaves the running server alone, then prints the command that restarts it. Until the restart, every command is refused with a version error.

### Remove

On macOS:

```bash
launchctl bootout "gui/$(id -u)/com.github.quiet-node.bagang"
rm ~/Library/LaunchAgents/com.github.quiet-node.bagang.plist ~/.local/bin/bagang
```

On Linux:

```bash
systemctl --user disable --now bagang.service
rm ~/.config/systemd/user/bagang.service ~/.local/bin/bagang
systemctl --user daemon-reload
```

This leaves the data folder, which holds the database and its backups, in place ([ADR-0017](docs/decisions/0017-data-folder-backups-and-upgrades.md)).

## For agents

The Agent Skill that teaches an agent to use the `bagang` command-line tool is the folder [`skills/bagang`](skills/bagang/SKILL.md). Copy it, or link it, into the skills folder of your agent. Key limits hold only against an agent that cannot run programs under your account. An agent that works unattended, or that reads bank text, is connected through MCP and is given no terminal under your account. The command-line tool is for you and for agents you supervise. Bagang cannot stop an agent from sending out data it was allowed to read, so an agent that reads bank text should also have no way to send messages or reach the web: that is a second setup rule beside the first, and the risk that remains if you ignore it ([ADR-0008](docs/decisions/0008-untrusted-bank-text.md)). The Skill tells an agent never to send transaction data anywhere and never to open a link found in bank text. No agent is listed as supported yet.

## Documents

- [Product requirements](docs/prd/product-requirements.md): vision, scope, success metrics, operations, architecture, and roadmap.
- [Decision records](docs/decisions/): one record for each design decision, with the facts checked, the alternatives, and the open items.

## Contributing

Outside contributions are not accepted yet. See [CONTRIBUTING.md](CONTRIBUTING.md).

## License

[AGPL-3.0](LICENSE).
