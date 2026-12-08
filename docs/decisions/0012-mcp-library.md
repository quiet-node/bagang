# ADR-0012: MCP library: rmcp, pinned, behind the engine's own guards

- **Status:** Accepted
- **Date:** 2026-12-02
- **Amended:** 2026-12-06, features limited, Origin and Host settings named, request size and time limits, every agent write safe to repeat, conformance check stays non-blocking at first ([foundation audit](../audit/2026-12-06-foundation-audit.md))
- **Amended:** 2026-12-06, the advisory-failure procedure moved to [ADR-0020](0020-code-layout-and-rust-tools.md) decision 4 as a general rule (build-readiness audit)
- **Amended:** 2026-12-08, the first result of the conformance suite and the first real client recorded (issue #13)
- **Amended:** 2026-12-08, the revision each tested client speaks recorded (issue #30)

## Context

MCP is served by the engine server itself, as one path on its local HTTP listener ([ADR-0010](0010-process-architecture.md)). The engine offers ten tools through it, one for each agent operation ([ADR-0025](0025-operation-contract.md)), and uses the protocol's feature for asking the user a question ([ADR-0009](0009-owner-approval-for-category-changes.md)). This record settles whether the engine uses a library for the protocol, and which one.

The following was checked on 2026-12-02.

- **The official library is the standard.** rmcp 3.12.0 is the Rust library published by the MCP project; 3.12.1 was the current release on 2026-12-06. 2,693 packages depend on it, against 56 for the next library. OpenAI Codex, Goose, Apollo MCP Server, and SurrealDB use it, and SurrealDB serves MCP from inside its database server.
- **The protocol changes between revisions.** The revision dated 2026-07-28 removed the opening handshake and protocol sessions. Clients on this revision send a request again after a broken stream. A server no longer sends a question to the user as a request of its own. The question travels in the result of a tool call, and the client calls again with the answer. The specification says a server "MUST treat `requestState` as an attacker-controlled input".
- **Clients are on different revisions.** Zed's client names 2025-11-25 as its latest revision, and Gemini CLI depends on version 1 of the TypeScript library. rmcp states that it implements 2026-07-28 "while remaining fully compatible with the `2025-11-25` release and earlier versions".
- **rmcp changes quickly.** It published two major versions with breaking changes in the middle of 2026, the second on the day the 2026-07-28 revision was released. OpenAI Codex pins it to one exact version.
- **rmcp has had security defects.** Three high-severity advisories concern its HTTP server in 2026: a missing check that allowed DNS rebinding, a session table that grew without limit, and a cache that grew without limit. Two of them could be triggered by a caller that had not authenticated. All are fixed.
- **One protection is off by default.** rmcp's list of allowed origins "Defaults to an empty list, which disables Origin validation for backward compatibility". The check of the Host header is a separate setting, and by default it allows only the local machine. A request with no Origin header passes the Origin check even when it is switched on. Programs that are not browsers send none.
- **Default features pull in an unmaintained package.** rmcp's default features include chrono, which the RustSec advisory database flags as unmaintained (reported 2026-09-14, published 2026-11-17 as RUSTSEC-2026-0543). The engine's dependency check would fail. Built with default features off, as listed in decision 7, a scratch project had no chrono in its dependency tree and the advisory check passed.
- **Size limit.** rmcp enforces a request body limit of its own, 4 MiB by default.
- **Conformance can be tested.** The MCP project publishes a conformance test suite that runs against a server's address.

## Decision

1. **The engine uses rmcp to serve MCP.** It uses the library's HTTP server for tools and for asking the user.
2. **rmcp is pinned to one exact version.** The pin is the current release when the first code is written. An upgrade is a deliberate change, made after reading the release notes and the advisories. When the dependency check fails on an advisory, the procedure in [ADR-0020](0020-code-layout-and-rust-tools.md) decision 4 applies.
3. **The engine's own guards run before rmcp sees a request.** They are the key check ([ADR-0005](0005-agent-keys.md)), a limit on request size, and a time limit. The key check comes before rmcp creates any session. The request size limit is 1 MiB, which stays below rmcp's own limit. The time limit is 30 seconds and bounds the engine's handling of one request. It does not bound waiting for an answer in a client's dialog: the held request waits, up to its 7 days ([ADR-0009](0009-owner-approval-for-category-changes.md)). It does not stop a write that has begun: the write runs to completion ([ADR-0011](0011-database-access.md)). When the time limit passes, the error says that the outcome is unknown and that sending the request again is safe (decision 8).
4. **Origin validation is switched on explicitly.** The engine calls `enforce_origin_validation()` with an empty list of allowed origins, which refuses every request that carries an Origin header. The list of allowed hosts keeps rmcp's default, which is limited to the local machine. Tests send a request with the Origin `http://localhost:3000`, which must be refused with status 403, and a request with a wrong Host, which must be refused. A request with no Origin still passes, so the key check stays mandatory.
5. **The engine serves clients on older and newer revisions**, through rmcp. Engine tests run the approval flow against a client in the style of 2025-11-25 and against a client in the style of 2026-07-28. A client path that cannot show the question to the owner falls back to the owner command ([ADR-0009](0009-owner-approval-for-category-changes.md)).
6. **The official conformance suite runs against the engine's MCP path.** It runs when the MCP path is first built. After that it is an automated check that does not block merging, until its coverage has been reviewed.
7. **rmcp is built with default features off.** The engine switches on `server`, `macros`, `base64`, `elicitation`, `request-state`, and `transport-streamable-http-server`, and nothing else.
8. **Every agent write is safe to repeat,** by the rules in [ADR-0025](0025-operation-contract.md) decisions 15 and 16. No general idempotency key is added. A test calls every write twice.

## Alternatives considered

- **A protocol layer written in the project.** For the newest revision alone it is small. The engine would also have to serve clients on older revisions, which is the difficult part, and would have to follow every later revision itself. No server among the Rust projects examined does this. Zed wrote its own client and adopted a revision about five months after it was published.
- **Another library.** The others examined have one or two maintainers and few dependents.
- **A caller-supplied idempotency key on every write.** It would add storage and rules for operations that are already safe to repeat by their own rule.
- **A version range instead of an exact pin.** Most projects examined use a range. A pin trades automatic fixes for control over when breaking changes and new defects arrive.

## Consequences

- A pinned version receives no fixes by itself. The project has to watch rmcp's advisories and upgrade when one applies.
- A defect in rmcp runs inside the engine's process. The guards in decision 3 limit what an unauthenticated or oversized request can reach.
- Approval of a category change is decided by the held request in the engine's database. State that a client sends back is never trusted to prove an approval.
- The same question to the owner is written for both ways of asking, the older one and the newer one. rmcp provides both.
- A write whose time limit passed still completes. The caller learns the result by sending it again.
- A feature of rmcp that the engine later needs has to be switched on deliberately.

## First conformance run

Recorded 2026-12-08, for decision 6, when the MCP path was first built (issue #13). The engine ran rmcp 3.12.1, the current release on that day; the RustSec advisories for rmcp were all fixed in earlier releases (RUSTSEC-2026-0189, -0457, -0461, -0462). The suite was `@modelcontextprotocol/conformance` 0.2.0-alpha.12. The release marked latest, 0.1.16 from March 2026, predates the 2026-07-28 revision.

The suite sends no key, so it ran through a relay on 127.0.0.1 that added a full key's `Authorization` header and passed each request on to `/mcp`.

- **Default suite:** 39 checks passed, 26 failed. **`--requirements 2026-07-28`:** 96 passed, 71 failed.
- **Every failure is a feature the engine does not offer, or a check that relies on one.**
  - The suite's fixture tools (`test_simple_text` and others), prompts, resources, completion, logging, sampling, tasks, and the `input-required` scenarios. The engine offers only its own tools.
  - Checks marked "not testable" because those tools are missing.
  - Caching hints for prompts and resources, which the engine does not list.
- **The DNS-rebinding scenario, run directly without the relay:**
  - A request naming another host was refused.
  - A request with a localhost Origin was refused with 403. This is by design: decision 4 refuses every request that carries an Origin.
- **Passing scenarios:** initialize, session lifecycle, ping, `tools/list`, multiple SSE streams, the 2026-07-28 stateless checks the engine can serve, resource-not-found, and HTTP header validation.

The suite's coverage has to be reviewed before its check can block merging (Open items).

## First real client

On 2026-12-08, Claude Code 2.1.300 ran the write and the read through `/mcp`, with `claude -p` and a one-run `--mcp-config` file. The file's header was `Authorization: Bearer ${BAGANG_API_KEY}`.

- **Variable set to a full key:** `edit_categories` held a request, and `history` returned it with the key's name as agent.
- **Variable unset:** Claude Code sent a header the engine refused as `key_unknown` (HTTP 401). It reported the server as failed to connect, and no tool ran.

## Revisions the clients speak

Recorded 2026-12-08 for issue #30. A relay in front of `/mcp` logged what each client sent, and the engine ran rmcp 3.12.1.

- **Claude Code 2.1.300: 2026-07-28.** It opens with `server/discover` and sends `MCP-Protocol-Version: 2026-07-28` on each request. It also sends an `initialize` offering 2025-11-25, as a fallback.
- **OpenAI Codex CLI 0.174.0: 2025-06-18.** It opens with `initialize` offering 2025-06-18, and the engine answers 2025-06-18.
- **Claude desktop app 18.35363.2, Chat: 2025-11-25, as seen through the local helper `mcp-remote` 0.18.0.** The helper sends `initialize` offering 2025-11-25, and names the client "claude-ai (via mcp-remote 0.18.0)". What reaches the engine is the helper's revision, not the app's.

## Open items

- Which revision each supported agent client speaks is recorded above, for the clients tested. It is checked again when the list of supported clients is set.
- The conformance suite is an early release. Its coverage has to be reviewed when it is first run, after which the check can block merging.
