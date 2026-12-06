# ADR-0014: Standard building blocks

- **Status:** Accepted
- **Date:** 2026-12-02
- **Amended:** 2026-12-03, source of trusted certificates settled
- **Amended:** 2026-12-06, two routers instead of shared routes, daily log files, money sign rule, chrono and jiff wording, release profile settings ([foundation audit](../audit/2026-12-06-foundation-audit.md))
- **Amended:** 2026-12-06, the log rotation package, packages for hashing, random bytes, property tests and temporary folders named, the dev profile also ends the process on a panic (build-readiness audit)

## Context

Beyond the database library ([ADR-0011](0011-database-access.md)) and the MCP library ([ADR-0012](0012-mcp-library.md)), the engine needs the parts every Rust server and command-line tool needs. For each part one choice is the established standard. This record lists them so that they are not chosen again piece by piece.

The following was checked on 2026-12-02.

- rmcp requires the tokio runtime.
- SurrealDB, Apollo MCP Server, OpenAI Codex, and Goose serve rmcp through axum. axum has an official example that serves the same routes on a Unix socket. The tower-http package provides a limit on request size and a time limit for requests.
- reqwest can send requests over a Unix socket. The smaller client, ureq, cannot; a request for it is open.
- reqwest uses rustls for encrypted connections by default.
- Cargo, uv, ripgrep, OpenAI Codex, Deno, Goose, and Atuin all use serde for JSON.
- Cargo, uv, OpenAI Codex, Goose, and Atuin use clap, which generates help text. ripgrep uses a smaller parser that generates none.
- chrono was reported as unmaintained on 2026-09-14, and published in the RustSec advisory database on 2026-11-17 as RUSTSEC-2026-0543. rmcp pulls in chrono only through its default features, which the engine leaves off ([ADR-0012](0012-mcp-library.md)). Cargo, uv, and Atuin use jiff.
- Stripe represents an amount as "A positive integer representing how much to charge in the smallest currency unit".

The following was checked on 2026-12-03, for the certificates the engine trusts when it calls the bank provider.

- reqwest 0.13.5 checks certificates through the operating system by default. Its change log states that "`rustls-platform-verifier` is used by default".
- That verifier's documentation says it "is widely deployed by several applications that use the `rustls` stack, such as 1Password, Bitwarden, Signal, and `rustup`". On macOS it uses the system's own verification, which checks for revoked certificates. On Linux it reads the system's list and does not check for revoked certificates. Go's standard library also verifies through the system on macOS.
- uv and Deno instead ship Mozilla's list inside the program by default, and both offer a switch to the system's certificates.
- Plaid's API documentation states that "Clients must use an up to date root certificate bundle as the only TLS verification path; certificate pinning should never be used."

The following was checked on 2026-12-06, on crates.io and in the RustSec advisory database, for the packages named in decisions 8 and 12.

- **proptest:** 1.12.0, released 2026-10-10, MIT OR Apache-2.0. No advisory.
- **tempfile:** 3.27.0, released 2026-03-11, MIT OR Apache-2.0. No advisory.
- **sha2:** 0.11.3, released 2026-11-30, MIT OR Apache-2.0, from the RustCrypto project. Its one advisory, RUSTSEC-2021-0100, concerns version 0.9.7 only.
- **getrandom:** 0.4.3, released 2026-06-17, MIT OR Apache-2.0, from the rust-random project. No advisory.
- **tracing-appender:** 0.2.5, released 2026-04-17, MIT, from the tokio project's tracing repository. No advisory. Its rolling file writer takes `Rotation::DAILY` and `max_log_files`.

## Decision

1. **Runtime:** tokio.
2. **HTTP server:** axum, with tower-http for the size limit and the time limit. The server builds two routers. The agent router is mounted on the local HTTP listener. The owner router is mounted on the owner-only Unix socket and never on the HTTP port.
3. **HTTP client:** reqwest, for the command-line tool's requests to the server and for the server's calls to the bank provider.
4. **Encrypted connections:** rustls. Certificates are checked by the operating system's own verifier, which is reqwest's default. No certificate is pinned.
5. **JSON:** serde and serde_json.
6. **Command-line parsing:** clap. Its generated help text is how an agent learns the tool.
7. **Errors:** thiserror for the engine's own error types and anyhow at the top level of the program.
8. **Logging:** tracing. Logs are written to a `logs` folder inside the data folder, one file a day, and the last 14 files are kept. The daily rotation uses tracing-appender, with `Rotation::DAILY` and `max_log_files(15)`, because the library's documentation says the number of files kept can dip below the maximum and advises passing one more than the number needed.
9. **Dates and times:** jiff.
10. **Money:** whole cents, stored as an `i64`. Positive means money left the account. The rules are in [ADR-0023](0023-data-model-and-money-rules.md).
11. **The release profile keeps overflow checks on. The dev and release profiles end the process on a panic; tests unwind because Cargo ignores the setting for them.** A wrong sum stops the program instead of wrapping around, and a panic is never left running half-alive. The release profile applies to every build compiled with it, the release build that the release workflow makes included ([ADR-0017](0017-data-folder-backups-and-upgrades.md) decision 17). See [ADR-0026](0026-test-strategy-and-engineering-standards.md).
12. **Further packages:** sha2 for SHA-256 and getrandom for random bytes from the operating system ([ADR-0005](0005-agent-keys.md) decision 3); proptest for property tests and tempfile for temporary folders, both as dev-dependencies only ([ADR-0026](0026-test-strategy-and-engineering-standards.md)).

Only the features of each package that the engine uses are switched on.

## Alternatives considered

- **hyper without a framework.** The engine would write its own routing and request handling for little saving, since rmcp needs the same underlying packages.
- **actix-web.** It cannot mount the kind of service rmcp provides, and it had six advisories in November 2026.
- **ureq.** Smaller, but it cannot use the Unix socket.
- **A smaller command-line parser.** It saves about half a megabyte and generates no help text.
- **chrono or time.** chrono is reported as unmaintained (RUSTSEC-2026-0543).
- **The same routes on the HTTP port and on the Unix socket** (decision 2 as first written). The socket needs no key, so every owner route would also have been reachable through the HTTP port.
- **A decimal number type for money.** Not needed for one currency whose smallest unit is the cent.
- **A list of trusted certificate authorities built into the program.** It goes out of date until a new version of the engine is released, and projects that ship one also keep a switch to the system's certificates, which makes two paths.
- **Reading the system's list and checking certificates in the program.** The verifier's documentation describes this as weaker: it ignores limits the system places on certificate authorities and does not check for revoked certificates.
- **Pinning Plaid's certificate.** Plaid forbids it.

## Consequences

- The command-line tool is the same program as the server, so it carries the asynchronous client and runtime. Its start-up time has not been measured.
- A percentage or an interest calculation would need more than whole cents. Version 1 has neither.
- A certificate authority that the owner, or software on the machine, adds to the system's trusted list is trusted by the engine as well. Software that inspects encrypted traffic could then read the calls to the bank provider.
- On Linux, revoked certificates are not detected.

## Open items

- The start-up time of the command-line tool, to be measured, because agents run it many times.
