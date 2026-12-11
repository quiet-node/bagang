# ADR-0010: Process architecture: one program, one server, two local channels

- **Status:** Accepted
- **Date:** 2026-12-02
- **Amended:** 2026-12-03, version 1 runs as a plain program and not in a container ([ADR-0015](0015-packaging-and-running.md))
- **Amended:** 2026-12-06, two routers, owner socket location, status and connecting a bank on the owner channel, setup rule for unattended agents, only a release build uses the default folder and port ([foundation audit](../audit/2026-12-06-foundation-audit.md))
- **Amended:** 2026-12-08, what counts as an agent with no terminal or a confined agent defined as a test of each agent; an agent not shown to pass it has the owner's power (readiness audit, finding SEC-3)
- **Amended:** 2026-12-08, the test of an agent also covers other agents' keys and the files the owner's account runs or loads, and states what it cannot cover (decision 9; readiness audit, finding SEC-3)
- **Amended:** 2026-12-11, the question restore asks before it loses a bank connection guards against a mistake and is not an access control (Alternatives; #151)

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
2. **One always-on server process owns the database.** No other process opens the database file. The server polls the bank provider and makes the daily backup itself. Connecting a bank is owned by the server too: it stores the sign-in session and polls for its result, so a lost command does not strand a finished sign-in ([ADR-0013](0013-bank-client-and-connecting-a-bank.md)).
3. **Version 1 serves agents on the same machine as the engine.** Reaching agents on another machine or in the cloud is later work with its own decision, because it needs exposure to the internet, encryption in transit, and a stronger sign-in.
4. **Agents reach the server over HTTP on the loopback address.** Every request carries the agent's key ([ADR-0005](0005-agent-keys.md)). The server checks the Host and Origin headers and refuses a request that does not name the server itself or that comes from a web page.
5. **The command-line tool uses that same HTTP interface.** The interface is internal to the project. It is not a public, documented API.
6. **Owner-only commands travel over a Unix socket and nowhere else.** The server builds two routers: the agent router is served on the HTTP listener, and the owner router is mounted on the Unix socket only. The socket is `owner.sock` in the data folder ([ADR-0017](0017-data-folder-backups-and-upgrades.md)), which only the engine's account can open. macOS holds a socket's path in 104 bytes, so the server refuses to start when the path is 104 bytes or longer. The HTTP listener does not offer owner commands at all. `bagang status` is an owner command and needs no key. The owner runs them in a terminal on the machine that runs the engine. There is no owner password.
7. **MCP is served by the server itself.** It is one path on the same HTTP listener. MCP is how the engine serves agents with no terminal and agents whose commands are confined, and it carries approval of a category change through the client's own dialog ([ADR-0009](0009-owner-approval-for-category-changes.md)). There is no separate MCP program and no mode in which an agent's client starts a helper program.
8. **The engine does not defend against a program that runs under its account.** Such a program has the owner's power: it can reach the owner channel, the database file, and the Plaid key file, and no key limits it. In version 1 the engine runs under the owner's own account ([ADR-0015](0015-packaging-and-running.md)), so this covers every program the owner runs. The documentation says so plainly.
9. **An agent that works unattended, or that reads bank text, is connected through MCP and is given no terminal under the owner's account.** The command-line tool is for the owner and for agents the owner supervises, and it stays the primary interface for supervised use. An agent counts as having no terminal, or as confined, only when it passes the test of [ADR-0005](0005-agent-keys.md) decision 9: none of its tools, its shell and its own file tools alike, can reach the data folder or the backups folder, connect to `owner.sock`, read another agent's key, or write a file that the owner's account runs or loads, its own workspace included. An agent not shown to pass that test is treated as having the owner's power, whatever sandbox it runs in. Running the engine under a separate account stays on the roadmap as the measure that closes the gap in decision 8.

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
- **An owner password, a typed confirmation, or a check for a real terminal on owner commands.** A program running as the owner can copy the database file directly, so each of these is bypassed. Red Hat removed a similar terminal check from its default sudo configuration. This stays rejected as a security measure. The yes or no question that `bagang restore` asks, at a terminal, before it loses a bank connection made after the backup ([ADR-0017](0017-data-folder-backups-and-upgrades.md) decision 15) is not an access control: it guards the owner against a mistake, and `--yes`, or any program running as the owner, passes it.

## Consequences

- A process is always running and a local port is open. Both are defended and maintained for as long as the engine runs.
- In version 1 the server and its MCP path serve what a design with no server cannot: agents with no terminal, agents whose commands are confined, and approval through the client's dialog. The same server lets the remote interface be an addition and not a rewrite.
- Key limits hold against an agent that cannot run programs under the owner's account: an agent connected through MCP with no terminal, or an agent whose commands are confined by a sandbox, each shown by the test of decision 9. They do not hold against an agent that can, which is why decision 9 connects an unattended agent through MCP only.
- Development and tests never touch the owner's data: `BAGANG_DATA_DIR` moves the data folder, only a build made by the release workflow may use the default folder and the default port, tests use a folder and port of their own, and one data folder holds one Plaid environment ([ADR-0017](0017-data-folder-backups-and-upgrades.md)).
- An agent client that can connect to MCP only by starting a helper program cannot connect. A bridge is added only when a real client needs it.
- The owner types owner commands in a terminal on the machine that runs the engine.

## Open items

- How "connect a bank" shows the bank provider's sign-in page in the owner's browser was settled in [ADR-0013](0013-bank-client-and-connecting-a-bank.md): the page is hosted by the bank provider, so no step uses the HTTP listener.
- Whether the engine runs under an account separate from the owner's was settled in [ADR-0015](0015-packaging-and-running.md): version 1 runs under the owner's account, and a setup that separates them is placed on the roadmap.
- The remote interface for agents on another machine and in the cloud, to be placed on the roadmap.
- Which agent clients support MCP only through a helper program.
- The port, how the command-line tool finds the server and its key, and what it does when its version differs from the server's were settled in [ADR-0016](0016-local-address-and-finding-the-engine.md).
