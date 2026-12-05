# ADR-0010: Process architecture: one program, one server, two local channels

- **Status:** Accepted
- **Date:** 2026-12-02
- **Amended:** 2026-12-03, version 1 runs as a plain program and not in a container ([ADR-0015](0015-packaging-and-running.md))

## Context

The engine has three jobs: a server that owns the data and polls the bank provider, a command-line tool, and an MCP interface. This record settles how many programs there are, whether a server must exist at all, how agents reach it, where the owner-only commands live, and how MCP attaches.

The following was checked on 2026-12-01 and 2026-12-02.

- **One program is the norm when one team ships server and client.** Consul's documentation calls it "only a single command-line application", and Vault's command-line tool "is a static binary that wraps the Vault API". Projects that split into several programs do so for separate release schedules, client-only machines, or privilege separation.
- **A design with no server works technically.** SQLite's FAQ states that "Multiple processes can have the same database open at the same time". Plaid checks a bank one to four times a day and returns every change since the last call, so fetching on demand loses nothing. hledger and Beancount, which serve one person on one machine, run with no server.
- **Agents in the cloud can reach only a server.** Anthropic's documentation for custom connectors says Claude connects "from Anthropic's cloud infrastructure, rather than from your local device", and its API documentation says "Local STDIO servers cannot be connected directly". OpenAI's documentation describes connecting models to remote MCP servers.
- **A local port without a key is attacked through the browser.** Ollama (CVE-2024-28224) and Caddy (CVE-2026-27589) were both reachable by a web page. Syncthing requires a key and checks the Host header. The MCP specification requires servers that use HTTP to validate the Origin header and advises local servers to listen on localhost only.
- **Operator control is kept off the network where it can be.** Docker moved its control interface from a local port to a Unix socket because the port was "prone to cross-site request forgery attacks". Caddy's source notes that "Browsers do not allow access to unix sockets". PostgreSQL keeps separate rules for local socket connections and network connections. Gitea and Pi-hole instead store a secret in a file and send it over the normal port, and Pi-hole limits what that secret may do "for security reasons".
- **No application can defend against a program running as its own owner.** Chromium's security FAQ states that "there is no way for Chrome (or any application) to defend against" software that runs "with the privileges of your operating system user account". On Linux the root account "owns the Unix socket" of Docker "and other users can only access it using sudo". Docker Desktop for Mac "is run as an unprivileged user", so any program of that user can control its containers.

The product is built for AI agents of any kind. That aim, and not the bank polling or the daily backup, is the reason a server exists.

## Decision

1. **One program.** Its server mode is the engine. Every other command is a thin client that sends a request to the server and prints the answer.
2. **One always-on server process owns the database.** No other process opens the database file. The server polls the bank provider and makes the daily backup itself.
3. **Version 1 serves agents on the same machine as the engine.** Reaching agents on another machine or in the cloud is later work with its own decision, because it needs exposure to the internet, encryption in transit, and a stronger sign-in.
4. **Agents reach the server over HTTP on the loopback address.** Every request carries the agent's key ([ADR-0005](0005-agent-keys.md)). The server checks the Host and Origin headers and refuses a request that does not name the server itself or that comes from a web page.
5. **The command-line tool uses that same HTTP interface.** The interface is internal to the project. It is not a public, documented API.
6. **Owner-only commands travel over a Unix socket and nowhere else.** The socket lives in a folder that only the engine's account can open. The HTTP listener does not offer these commands at all. The owner runs them in a terminal on the machine that runs the engine. There is no owner password.
7. **MCP is served by the server itself.** It is one path on the same HTTP listener. There is no separate MCP program and no mode in which an agent's client starts a helper program.
8. **The engine does not defend against a program that runs under its account.** Such a program has the owner's power. In version 1 the engine runs under the owner's own account ([ADR-0015](0015-packaging-and-running.md)), so this covers every program the owner runs. The documentation says so plainly.

## Alternatives considered

- **Several programs.** Needed only for separate release schedules or client-only machines. Neither applies.
- **No server; each command opens the database.** Simpler, with nothing running and no open port. It cannot serve an agent on another machine or in the cloud, and an agent that runs the command must be able to open the database file, so no key limit can hold against it.
- **Cloud agents in version 1.** Exposing a server that holds financial data to the internet is the riskiest piece of work, and it should follow a core that is proven on real data.
- **A Unix socket for agents.** Agent clients accept a command or an address, not a socket path.
- **A local port without a key.** The Ollama and Caddy incidents.
- **MCP through a helper program started by the agent's client.** The helper would still call the server's address, so it adds a part and removes none, and cloud agents cannot use it. The MCP specification's advice prefers this form for local servers; the engine meets the specification's requirements for HTTP instead.
- **The command-line tool speaking MCP to the server.** One protocol instead of two, but it ties the primary interface to a protocol library that released six versions in five weeks.
- **An owner secret kept in a file and sent over the HTTP port.** One listener instead of two. The owner commands would sit on the port that web pages and stolen keys can try, guarded only by the correctness of the checking code, and a secret would exist that can leak.
- **A second local port for owner commands.** A web page can still reach it.
- **Owner commands that open the database themselves.** The most common pattern among self-hosted applications, but it makes a second writer.
- **An owner password, a typed confirmation, or a check for a real terminal on owner commands.** A program running as the owner can copy the database file directly, so each of these is bypassed. Red Hat removed a similar terminal check from its default sudo configuration.

## Consequences

- A process is always running and a local port is open. Both are defended and maintained for as long as the engine runs.
- In version 1 alone the server gives little over a design with no server for an agent that has a terminal on the same machine. The cost is carried so that the remote interface is an addition and not a rewrite.
- Key limits hold against an agent that cannot run programs under the owner's account: a chat application without a terminal, or an agent whose commands are confined. They do not hold against an agent that can.
- An agent client that can connect to MCP only by starting a helper program cannot connect. A bridge is added only when a real client needs it.
- The owner types owner commands in a terminal on the machine that runs the engine.

## Open items

- How "connect a bank" shows the bank provider's sign-in page in the owner's browser was settled in [ADR-0013](0013-bank-client-and-connecting-a-bank.md): the page is hosted by the bank provider, so no step uses the HTTP listener.
- Whether the engine runs under an account separate from the owner's was settled in [ADR-0015](0015-packaging-and-running.md): version 1 runs under the owner's account, and a setup that separates them is placed on the roadmap.
- The remote interface for agents on another machine and in the cloud, to be placed on the roadmap.
- Which agent clients support MCP only through a helper program.
- The port, how the command-line tool finds the server and its key, and what it does when its version differs from the server's were settled in [ADR-0016](0016-local-address-and-finding-the-engine.md).
- The exact location of the owner socket.
