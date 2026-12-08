# ADR-0022: Release pipeline: the project's own Homebrew tap and prebuilt programs

- **Status:** Accepted
- **Date:** 2026-12-06
- **Amended:** 2026-12-06, the tap's account and install command, tag ruleset, pinned actions, the Linux build runner, a schema change in the second release, the release build marked by the workflow ([foundation audit](../audit/2026-12-06-foundation-audit.md))
- **Amended:** 2026-12-06, the repository is private until the project is open sourced, so the binding merge gate is deferred and the merge rules are guidance until then ([ADR-0019](0019-license-and-repository.md))
- **Amended:** 2026-12-08, the repository is public: the attestation is no longer deferred, the tag ruleset is on with an admin bypass, and the formula needs no token (decisions 4, 9, and 10, Consequences, open items) (readiness audit, findings DEP-03 and F2)
- **Amended:** 2026-12-06, how the workflow marks a release build named, the Linux test machine named by its C library (build-readiness audit)

## Context

The owner installs, starts, and upgrades the engine with Homebrew, and a plain download is the second way to install ([ADR-0015](0015-packaging-and-running.md)). This record settles where the Homebrew formula lives, what a release contains, how it is built, and which machines it is built for.

The following was checked on 2026-12-05.

- **Homebrew's main list is closed to a new project.** It requires a stable release and a build from source. For software submitted by its own author it requires 225 stars, and it refuses a repository that is "less than 30 days old".
- **A tap is a formula list that a project keeps itself.** Litestream is installed from its own tap.
- **A formula can declare a service.** The formulae of Atuin, Ollama, Syncthing, and Tailscale each contain a `service` block, which is what `brew services start` runs.
- **The release generator dist does not fit.** Its documentation states that "the core Homebrew tap does not accept prebuilt binaries from third parties" and that it "Does not support creating a formula which builds from source". The formula it generates has no `service` block, and it does not notarize.
- **A program installed by a formula is not quarantined.** Programs installed by Homebrew formulae on the development Mac carry no `com.apple.quarantine` mark. Homebrew casks are quarantined.
- **Intel Macs.** Homebrew places macOS on Intel in its third and lowest support tier.
- **Signing.** An Apple Developer ID costs 99 US dollars a year. GitHub's artifact attestations record which workflow built a file and reach SLSA Build Level 2.
- **zoxide publishes prebuilt programs** from a workflow written by hand in its repository.

## Decision

1. **The formula lives in the project's own tap,** a repository named `homebrew-tap` under `quiet-node`, the account that owns the project's repository ([ADR-0018](0018-product-name.md)). Only the owner pushes to the tap.
2. **A release is a set of prebuilt programs** attached to a GitHub release, one archive for each target.
3. **Three targets are built:** `aarch64-apple-darwin`, `x86_64-unknown-linux-gnu`, and `aarch64-unknown-linux-gnu`. SQLite is built into each ([ADR-0011](0011-database-access.md)).
4. **Each archive has a `.sha256` file and a GitHub artifact attestation.** On the Free plan, GitHub offers artifact attestations only for public repositories; the repository is public since 2026-12-07 ([ADR-0019](0019-license-and-repository.md) decision 3).
5. **One workflow, written in the repository, builds a release** when a version tag is pushed. It builds with `--locked` ([ADR-0020](0020-code-layout-and-rust-tools.md)). It marks each build as a release build when it compiles it: the workflow sets `BAGANG_RELEASE_BUILD=1` at compile time, and the program reads it once in `main` with `option_env!` and passes it down as a bool. The build is a release build only when the value is exactly `1` (`option_env!("BAGANG_RELEASE_BUILD") == Some("1")`); any other value, or none, makes a development build. Only a build with that mark may use the default data folder and the default port; every other build, including one compiled locally with the release profile, refuses both ([ADR-0017](0017-data-folder-backups-and-upgrades.md) decision 17).
6. **The formula declares the service** and marks it to be kept alive, as ADR-0015 requires.
7. **The formula is updated by hand for each release:** the version and the checksums.
8. **The first release is made in the first sprint,** before any bank code, so that installation and upgrade are tested on real machines early ([product requirements](../prd/product-requirements.md), section 8). The release `v0.0.2` carries a schema change, so that an upgrade of an installed engine and its database is proven.
9. **A second ruleset protects version tags.** Only the owner creates a tag that starts a release. The ruleset is on since 2026-12-07; repository admins may bypass it, so until the separate identity for agents exists, the rule is guidance in `CLAUDE.md` for agents ([ADR-0021](0021-gates-and-harness-build-order.md) decision 16).
10. **The release workflow refuses a tag whose commit is not on the default branch.** This check holds in any case.
11. **Every action in every workflow is pinned to a full commit hash,** and each workflow asks for the least permission it needs.
12. **The Linux programs are built on the oldest Ubuntu runner that GitHub still lists,** so that they link against an older C library and run on more systems.
13. **The install command names the tap in full:** `brew install quiet-node/tap/bagang`. The README and the tickets write that form only.

## Alternatives considered

- **Homebrew's main list.** The project does not meet its conditions today. It is reconsidered when it does.
- **dist, or GoReleaser.** Each generates the workflow and the formula. dist's formula lacks the service block the engine needs, so the formula would be written by hand in any case, and the generator would remain as a tool to pin and to understand.
- **A formula in the tap that builds from source.** Every install and upgrade would compile the engine and would need the Rust compiler on the owner's machine.
- **A Homebrew cask.** A cask is quarantined by macOS, and it cannot declare the service.
- **An Intel Mac build in version 1.** A fourth target to build and to test, on a system Homebrew supports least.
- **Building the Linux programs on the newest runner.** The programs would need a newer C library than older systems have.
- **Statically linked Linux builds (musl).** They run on any Linux system. They are a further pair of targets, and no need for them has appeared.
- **Signing and notarizing with an Apple Developer ID.** A yearly cost and an added step, for a warning that may not appear for a formula. It is decided by the test in the open items.
- **A tool that opens release pull requests automatically.** The version changes rarely enough to be done by hand.

## Consequences

- The owner installs with the tap's name in front of the formula's name: `brew install quiet-node/tap/bagang`. The tap's name follows the account that owns the repository.
- Homebrew 6.0.0 and later asks the owner to trust a tap. The short-name path, a `brew tap` followed by `brew install bagang`, fails until the tap is trusted with `brew trust`. The first-sprint runs on a clean machine try that path once and record the error message.
- An owner with an Intel Mac cannot install version 1 with Homebrew or from a release.
- The programs are not signed by Apple. A plain download through a browser is quarantined by macOS and may be refused until the owner allows it.
- An owner can verify a download with its checksum and its attestation.
- A second repository, the tap, is maintained, and each release needs a change to it, made by the owner.
- A release needs the owner, because only the owner creates a version tag. The tag ruleset lets repository admins bypass it, and agents act under the owner's account, so until the separate identity for agents exists, the rule that an agent never creates a tag is guidance in `CLAUDE.md` ([ADR-0021](0021-gates-and-harness-build-order.md) decisions 16 and 21). The release workflow still refuses a tag whose commit is not on the default branch.

## Open items

- Whether a formula in a tap can install a prebuilt archive from a release, and whether macOS then shows a warning. To be tested in the first sprint on a real Mac and on a clean Linux system. This also settles the first open item of ADR-0015.
- The version of the C library the Linux builds are built against, and whether they run on the systems Homebrew supports. To be confirmed in the first sprint: record the version from the build runner, and test the install on a second Linux machine whose C library is older than the build runner's, for example Debian 11 with glibc 2.31. Ubuntu 22.04 is not one: it is the oldest Ubuntu runner GitHub lists, with glibc 2.35 (checked on 2026-12-06). The result is recorded here.
- How the `aarch64` Linux target gets a C toolchain for the built-in SQLite: a native arm64 runner or a cross toolchain. Settled in the first-sprint release ticket.
- When to add signing and notarization, an Intel Mac build, and an application to Homebrew's main list.
