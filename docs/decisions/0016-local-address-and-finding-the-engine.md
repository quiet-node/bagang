# ADR-0016: Local address, and how a client finds the engine and its key

- **Status:** Accepted
- **Date:** 2026-12-03
- **Amended:** 2026-12-05, names of the key variable and the settings file settled ([ADR-0018](0018-product-name.md))
- **Amended:** 2026-12-06, status needs no key, data folder override, port and sandbox consequences corrected ([foundation audit](../audit/2026-12-06-foundation-audit.md))
- **Amended:** 2026-12-06, the version header, the route paths, and one request and response type per operation named, a port of 0 for tests (build-readiness audit)
- **Amended:** 2026-12-08, the owner replaces Homebrew with an install script in this repository ([ADR-0022](0022-release-pipeline.md) decision 1, #11) (Alternatives, Consequences)
- **Amended:** 2026-12-13, the port can be taken before the owner logs in (security audit) (Consequences)
- **Amended:** 2026-12-13, sandbox reach tested on macOS with Claude Code and OpenAI Codex; two open items answered in part, one narrowed ([product requirements](../prd/product-requirements.md) section 5, "Sandbox reach", #39) (Open items)

## Context

Agents reach the server over HTTP on the loopback address, and every request carries a key ([ADR-0010](0010-process-architecture.md), [ADR-0005](0005-agent-keys.md)). The engine is a plain program kept running by the system's service manager ([ADR-0015](0015-packaging-and-running.md)). This record settles the address and port, how a client learns them, how a key reaches a client, and what happens when the command-line tool and the running server are different versions.

The following was checked on 2026-12-03.

- **Local servers listen on the loopback address.** Ollama "binds 127.0.0.1 port 11434 by default", and Syncthing's default is 127.0.0.1:8384. The MCP specification says that local servers "SHOULD bind only to localhost (127.0.0.1)".
- **Port ranges.** RFC 6335 reserves ports 49152 to 65535 for temporary use. Linux hands out ports 32768 to 60999 by default, and the development Mac hands out 49152 to 65535. Port 12507 lies in a block the official registry lists as unassigned, 12346 to 12545, and has no known unofficial use.
- **`localhost` is not one address.** On the development Mac it resolves to both 127.0.0.1 and the IPv6 loopback address.
- **A port that moves breaks stored addresses.** Vite, a development server, "will automatically try the next available port", and a person reads the new address from the screen. An agent's settings hold a fixed address.
- **Agent clients take a key from an environment variable.** Claude Code expands `${VAR}` in the `headers` of an MCP server entry. OpenAI Codex has a `bearer_token_env_var` setting. GitHub's command-line tool reads its token from an environment variable, which "takes precedence over previously stored credentials".
- **A secret on the command line is recorded.** Docker's documentation says that passing a password through standard input "prevents the password from ending up in the shell's history, or log-files".
- **A Homebrew service does not see the owner's shell variables.** Its environment comes from the formula, as Ollama's formula shows, and from a file Homebrew keeps for that one service, `~/.homebrew/services/<formula>.env`.
- **Some agents block local addresses.** OpenAI Codex states that "By default, the agent runs with network access turned off", and that its default setting "blocks loopback, link-local, and private destinations". Claude Code's sandbox is off by default; when it is on, on Linux "A direct connection to `localhost` or `127.0.0.1` doesn't reach servers on the host".
- **An agent in a container has its own loopback address.** Claude Code's documentation says that in a development container commands "execute inside it rather than on the host machine".
- **HTTP libraries use a proxy unless told otherwise.** The reqwest documentation says "System proxies are enabled by default". Go's standard library makes an exception: when the host is "localhost" or a loopback address, no proxy is used.
- **Any program can listen on a free port.** On the development Mac an ordinary program was able to listen on port 12507.
- **Homebrew does not restart a service on upgrade.** It prints "To restart ... after an upgrade". After every upgrade the new command-line tool therefore meets the old server until the owner restarts it.
- **Others warn or refuse on a version difference.** Tailscale prints "Warning: client version ... != tailscaled server version", and Ollama prints a similar warning; both keep old and new versions compatible. Docker refuses a client it knows it cannot serve: "client version ... is too new".

The following was checked on 2026-12-05, for the names of the key variable and the settings file.

- **Tools name the key variable after the product, followed by `_API_KEY`.** Ollama's documentation says `export OLLAMA_API_KEY`, and the Anthropic and OpenAI libraries read `ANTHROPIC_API_KEY` and `OPENAI_API_KEY`. GitHub's command-line tool reads `GH_TOKEN`.
- **Settings files are JSON or TOML.** Docker's daemon reads `daemon.json`, and Claude Code reads `settings.json`. uv reads `uv.toml`, and Poetry reads `config.toml`. The engine already includes a JSON reader ([ADR-0014](0014-standard-building-blocks.md)); TOML would add a parser package.

## Decision

### Address

1. **The server listens on 127.0.0.1 only.** Version 1 has no setting that changes the address.
2. **The port is 12507.**
3. **If the port is taken, the server stops with a clear error.** It never chooses another port. A `settings.json` port of 0 asks the operating system for a free port; only tests use it ([ADR-0017](0017-data-folder-backups-and-upgrades.md) decision 18), and the server then reports the address it bound.
4. **One setting changes the port number.** It is kept in `settings.json`, a small file in the data folder ([ADR-0017](0017-data-folder-backups-and-upgrades.md)). The server and the command-line tool both read it. The file never holds a key.
5. **Documentation and examples write `127.0.0.1`, never `localhost`.**

### Finding the engine and its key

6. **The address is built into the command-line tool.** With the default port, a client needs no setup to find the server.
7. **A key reaches a client through one environment variable.** Its name is `BAGANG_API_KEY`. An MCP client sends the key in the request's authorization header, taken from the same variable where the client supports it.
8. **Each key is set in that agent's own settings.** It is not placed in the owner's shell profile, which every program started from a terminal reads.
9. **The command-line tool has no option that takes a key, and no shared file holds one.**
10. **A request without a key is refused with a clear error.** The command-line tool never falls back to the owner channel.
11. **Owner-only commands need no key, and every other command does.** `bagang status` is an owner command, so it needs no key ([ADR-0010](0010-process-architecture.md)). The owner makes a key for their own use, in the same way as for an agent.
12. **The command-line tool connects to the server directly.** It never uses a proxy for this connection.

### Versions

13. **The command-line tool and the server must be the same version.** Each request states the tool's version. When the two differ, the request is refused with an error that names both versions and the command that restarts the server. The same holds on the owner channel. Agents that connect through MCP do not use the tool and are not affected. The version travels in the `Bagang-Version` header. Agent routes are `POST /op/<operation>` plus `/mcp`, and owner routes are `POST /owner/<command>` on the socket. Each operation has one request type and one response type, shared by the command-line request body and the MCP input schema, and the adapters define no request or response types of their own.

### Data folder

14. **One variable, `BAGANG_DATA_DIR`, moves the data folder for the server and for the command-line tool.** Both then read the port from `settings.json` in that folder ([ADR-0017](0017-data-folder-backups-and-upgrades.md)).

## Alternatives considered

- **A setting for the listening address.** Its only use in version 1 would be to expose the server to the network, which the remote interface will do with its own protections.
- **A port chosen at each start, or the next free port.** The address stored in each agent's settings would stop working without explanation.
- **A port from the range systems hand out.** Another program could be given it by chance before the server starts.
- **The port setting in an environment variable.** A variable set in the owner's shell does not reach a server started by the service manager. A variable written into the service definition reaches the server but not the command-line tool, and it does not exist after a plain download.
- **`BAGANG_KEY` or `BAGANG_TOKEN` as the variable's name.** Both are shorter. The `_API_KEY` form is the one that the tools agents already use have in common, and these records call the secret a key.
- **A TOML settings file.** It is common among tools written in Rust and allows comments. It would add a parser package to hold one number.
- **A key as a command-line option.** It would be saved in the shell's history and shown in the list of running programs.
- **A key in a settings file that every client reads.** Every agent would use the same key, and the journal could no longer tell agents apart.
- **The owner channel as the fallback when no key is given.** Any agent with a terminal would then receive the owner's power by leaving its key out.
- **A warning when versions differ.** Enough for tools that promise compatibility between versions. The interface between the tool and the server is internal and promises none ([ADR-0010](0010-process-architecture.md)), so a mismatched request could write wrong data, and an agent can ignore a warning.
- **Negotiating a common version, as Docker does.** It needs a compatibility promise and the code to keep it.
- **`bagang status` as a command that needs a key.** Status reports the health of the server and its backups, which is owner information, and it must work before the first key is made.
- **Encrypting the local connection so that the server proves its identity.** A certificate would have to be created, stored, and trusted on each machine, against a program that already runs on the owner's machine.

## Consequences

- An agent whose commands run in a sandbox may be unable to reach the server until its settings allow the local address. The documentation gives the setting where one exists, and each supported agent is tested from start to finish.
- An agent that runs inside a container or a virtual machine cannot reach the server in version 1. Reaching it belongs to the remote interface.
- The connection is plain HTTP on the loopback address, so nothing proves which program answers on port 12507. If the server is stopped, another program on the machine could take the port and receive a key sent to it. That program may belong to another user of the same machine, who does not have the owner's power, so this goes beyond the limit recorded in ADR-0010. The server refuses to start while the port is taken, and the service starts only when the owner logs in, so another login account on the same machine can bind the port before that and hold it: the server then stops with `PortTaken` and the service manager keeps restarting it, so the hold lasts as long as that account wants. This needs a second login account on the machine, so the owner's machine should have no other login account that is not trusted.
- A key in an environment variable can be read by other programs running under the owner's account. That is the same limit.
- After each upgrade every command fails until the owner restarts the server. The error states the command.
- The owner holds a key of their own for everyday commands.
- The settings file allows no comments.
- A server started by the service manager does not see `BAGANG_DATA_DIR` set in the owner's shell, so the variable serves a server started from a shell, as in development and tests.

## Open items

- For each supported agent: whether its sandbox lets a command reach the server, the setting that allows it, and whether its MCP connection is affected. Tested on macOS on 2026-12-13 with Claude Code 2.1.341 (needs `sandbox.network.allowLocalBinding` true) and OpenAI Codex CLI 0.174.0 (needs `sandbox_workspace_write.network_access` true under `--sandbox workspace-write`); the MCP connection was tested on 2026-12-08. Still to be tested: one chat application, and Linux. Both must be done before the documentation for any agent is written.
- On Linux, Claude Code's `excludedCommands` setting is the only route for a sandboxed command to reach the server, and it removes the sandbox limits from that command. This is Claude Code's documentation as of 2026-12-13; no test on Linux has been run.
- Which address a sandboxed client must use where a sandbox treats `localhost` and `127.0.0.1` differently. On macOS, neither Claude Code's nor Codex's sandbox treated them differently on 2026-12-13, and the engine answers `localhost` with `host_refused`, so the answer there is 127.0.0.1. Linux and the chat application are untested.
- The owner's own key has no safe home beyond an environment variable, which other programs under the owner's account can read.
