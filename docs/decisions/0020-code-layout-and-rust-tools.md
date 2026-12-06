# ADR-0020: Code layout and Rust tools

- **Status:** Accepted
- **Date:** 2026-12-06
- **Amended:** 2026-12-06, coverage level, allowed licenses, lints, and release profile set, the release profile told apart from a release build ([foundation audit](../audit/2026-12-06-foundation-audit.md))
- **Amended:** 2026-12-06, the repository is private until the project is open sourced, so the binding merge gate is deferred and the merge rules are guidance until then ([ADR-0019](0019-license-and-repository.md))
- **Amended:** 2026-12-06, the exact lint names recorded (as built in #1 and #2)
- **Amended:** 2026-12-06, the storage and operations modules and where tests sit, the advisory-failure procedure and the rule for adding a package, why the lints stay at deny and not forbid, the dev profile also ends the process on a panic (build-readiness audit)

## Context

The engine is one program ([ADR-0010](0010-process-architecture.md)). This record settles how its source is laid out and which tools check it. [ADR-0001](0001-agent-harness.md) left the tool choices open until they could be checked against current documentation.

The following was checked on 2026-12-05.

- **Small and medium Rust programs are one package.** zoxide, bat, fd, and miniserve each build from a single package.
- **Workspaces belong to larger projects.** ripgrep has 9 packages, tokio 10, rustls 14, Atuin 15, uv 94, and OpenAI Codex 175.
- **The published advice ties a workspace to size.** matklad, an author of rust-analyzer, writes that Cargo "provides a set of good defaults for small projects", and recommends a flat workspace "for projects in between ten thousand and one million lines of code".
- **`cargo test` runs every kind of test.** The nextest runner states that it is "Up to 3× faster" and that "Doctests are currently not supported", so a project that uses it runs `cargo test --doc` as a second step. uv, OpenAI Codex, and tokio use nextest. rustls, Vaultwarden, Goose, and ripgrep use `cargo test`.
- **Coverage.** cargo-llvm-cov describes its purpose as "Generate very precise coverage data". cargo-tarpaulin's documentation says its results "may still contain minor inaccuracies".
- **Dependency checks.** cargo-deny checks advisories, licenses, banned packages, and package sources. uv, OpenAI Codex, Goose, rustls, and tokio use it. cargo-audit checks advisories only. cargo-vet requires a person to audit each dependency.
- **Lints.** Vaultwarden sets `unsafe_code = "forbid"` in its package settings. Treating clippy warnings as errors with `-D warnings`, and checking formatting with `cargo fmt --check`, are common to the projects above.
- **Reproducible builds.** uv, Atuin, Goose, Vaultwarden, and OpenAI Codex pin the compiler in `rust-toolchain.toml`. Programs commit `Cargo.lock`, and CI builds with `--locked` so that a build fails when the file is out of date.
- **No measurement was found** that compares build time or defect rates between these tools or layouts. The choices rest on what the projects above do.

## Decision

1. **The engine is one package with modules.** The boundaries from earlier records, such as the single storage boundary ([ADR-0002](0002-sqlite-storage.md)), are module boundaries. Items are visible outside their module only where another module needs them, with `pub(crate)`. The storage boundary is the `storage` module and the only user of rusqlite; each [ADR-0025](0025-operation-contract.md) operation is a function in the `ops` module; the HTTP, MCP, owner-socket and command-line adapters call `ops` and nothing depends on them. Tests sit in `#[cfg(test)]` modules beside the code, and a test that runs the built `bagang` program (exit codes, owner socket) goes in `tests/` using `env!("CARGO_BIN_EXE_bagang")`, so no module is widened to `pub` for a test.
2. **Tests run with `cargo test`.**
3. **Coverage is measured with cargo-llvm-cov,** in the hardening phase and in CI, not during implementation. The required level is 85% of lines ([ADR-0026](0026-test-strategy-and-engineering-standards.md)). Lines are counted rather than branches because branch coverage needs a nightly compiler, and the engine is built only with the compiler pinned by decision 7.
4. **Dependencies are checked with cargo-deny:** advisories, licenses, banned packages, and sources. The allowed licenses are MIT, Apache-2.0, Apache-2.0 WITH LLVM-exception, BSD-2-Clause, BSD-3-Clause, ISC, Unicode-3.0, Zlib, and CC0-1.0. A license is added to the list only through a pull request that the owner reviews once the repository is public, and until then through a pull request under the merge rules of [ADR-0021](0021-gates-and-harness-build-order.md) decision 21. The list is the project's reading of which licenses fit the AGPL-3.0 license ([ADR-0019](0019-license-and-repository.md)). It is not a lawyer's opinion. `unmaintained = "all"` is deliberate, because an unmaintained crate gets no security fixes; cargo-deny's default, `workspace`, would check only direct dependencies. When the cargo-deny advisory check fails, fix it first in its own pull request: update the crate with `cargo update -p <crate>`, or replace the dependency. `cargo update -p` stays inside the requirement in `Cargo.toml`; where the fixed version is outside it (an exact pin such as rmcp's, or an incompatible version), raise the requirement in the same pull request. If no fixed version exists, the owner decides on an `[advisories] ignore` entry with a `reason` and an `expiry`. A package that no record names is added only when the pull request says why the standard library or a named package cannot do the job; its default features are off, and its version requirement is a caret requirement.
5. **Clippy runs with `-D warnings`, and formatting is checked with `cargo fmt --check`.**
6. **Unsafe code is forbidden** in the engine's own source, with `unsafe_code = "forbid"` in the package's lint settings.
7. **The compiler version is pinned** in `rust-toolchain.toml`.
8. **`Cargo.lock` is committed,** and every build in CI and in the release uses `--locked`.
9. **Lints guard money and error handling.** An `allow` attribute needs a written reason, and so does an ignored test. Floating-point arithmetic and lossy casts are refused. `unwrap` and `expect` are refused outside tests. The lints, each set to deny in `Cargo.toml`, are `allow_attributes_without_reason`, `ignore_without_reason`, `float_arithmetic`, `cast_possible_truncation`, `cast_possible_wrap`, `cast_precision_loss`, `cast_sign_loss`, `unwrap_used`, and `expect_used`. `clippy.toml` allows `unwrap` and `expect` in tests ([ADR-0026](0026-test-strategy-and-engineering-standards.md)). They are not set to forbid because, as checked on 2026-12-06 with the pinned compiler 1.100.1 and clap 4.6.10 ([ADR-0014](0014-standard-building-blocks.md) decision 6), clap's `Parser` derive emits `#[allow(clippy::pedantic)]` and `#[allow(clippy::restriction)]`, which forbid refuses with `error[E0453]: allow(clippy::pedantic) incompatible with previous forbid` for the four cast lints and `error[E0453]: allow(clippy::restriction) incompatible with previous forbid` for `float_arithmetic` and `unwrap_used`.
10. **The dev and release profiles end the process on a panic,** so that the service manager restarts it; tests unwind because Cargo ignores the setting for them. The release profile also keeps overflow checks on ([ADR-0026](0026-test-strategy-and-engineering-standards.md)). The profile is a compiler setting. A release build is something narrower: only a build that the release workflow made and marked ([ADR-0017](0017-data-folder-backups-and-upgrades.md) decision 17).

## Alternatives considered

- **A workspace of several packages from the start.** Package boundaries are enforced by the compiler and can shorten rebuilds in a large project. The engine is far below the size at which the published advice recommends one, and each package adds a manifest and a public interface to maintain. A module can become a package later without changing its code.
- **cargo-nextest.** Faster on large test suites. It needs a second step for documentation tests, and the engine has no large suite yet.
- **cargo-tarpaulin.** Its own documentation reports inaccuracies.
- **Branch coverage.** It needs a nightly compiler, which the pinned compiler rules out.
- **cargo-audit.** It covers one of the four checks, and the license check is required by [ADR-0019](0019-license-and-repository.md).
- **cargo-vet.** It asks for a human audit of every dependency, which one owner cannot keep up.
- **An unpinned compiler.** A new compiler release could fail the lint gate on a pull request that changed nothing related.

## Consequences

- The compiler does not stop one module from reaching into another's crate-visible items. Review and the Rust standards skill ([ADR-0001](0001-agent-harness.md)) carry that boundary.
- A change anywhere recompiles the one package.
- The pinned compiler is updated by a deliberate pull request.
- Unsafe code inside dependencies, such as the SQLite binding, is outside the lint. The dependency checks cover those packages.

## Open items

- Whether to move to cargo-nextest, to be decided from the measured duration of the test suite.
