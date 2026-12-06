# ADR-0012: MCP library: rmcp, pinned, behind the engine's own guards

- **Status:** Accepted
- **Date:** 2026-12-02
- **Amended:** 2026-12-06, features limited, Origin and Host settings named, request size and time limits, every agent write safe to repeat, conformance check stays non-blocking at first ([foundation audit](../audit/2026-12-06-foundation-audit.md))
- **Amended:** 2026-12-06, the advisory-failure procedure moved to [ADR-0020](0020-code-layout-and-rust-tools.md) decision 4 as a general rule (build-readiness audit)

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

## Open items

- Which revision each supported agent client speaks, to be recorded with the list of supported clients.
- The conformance suite is an early release. Its coverage has to be reviewed when it is first run, after which the check can block merging.
