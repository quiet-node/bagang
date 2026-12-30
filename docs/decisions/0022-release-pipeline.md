# ADR-0022: Release pipeline: prebuilt programs and an install script

- **Status:** Accepted
- **Date:** 2026-12-06
- **Amended:** 2026-12-30, by the owner's decision in chat on that date, the orchestrating session may also create the version tag that starts a release (decision 9, Consequences, #593)
- **Amended:** 2026-12-06, the tap's account and install command, tag ruleset, pinned actions, the Linux build runner, a schema change in the second release, the release build marked by the workflow ([foundation audit](../audit/2026-12-06-foundation-audit.md))
- **Amended:** 2026-12-06, the repository is private until the project is open sourced, so the binding merge gate is deferred and the merge rules are guidance until then ([ADR-0019](0019-license-and-repository.md))
- **Amended:** 2026-12-08, the repository is public: the attestation is no longer deferred, the tag ruleset is on with an admin bypass, and the formula needs no token (decisions 4, 9, and 10, Consequences, open items) (readiness audit, findings DEP-03 and F2)
- **Amended:** 2026-12-06, how the workflow marks a release build named, the Linux test machine named by its C library (build-readiness audit)
- **Amended:** 2026-12-08, a release below 1.0.0 is a pre-release, the build runners and the `aarch64` Linux toolchain named, and the results of the first release recorded (decisions 2 and 12, Results, open items) (#10)
- **Amended:** 2026-12-08, the owner replaces the Homebrew tap with an install script in this repository, and the Linux programs need glibc 2.34 or later (decisions 1, 6, 7, and 13, Consequences, open items) (#11)
- **Amended:** 2026-12-08, the install on a real Mac recorded: macOS shows no warning (Results, open items) (#11)
- **Amended:** 2026-12-21, a release is refused while an issue with the label `money-loss` is open; ticket #214 builds the check (decision 14)
- **Amended:** 2026-12-22, the systems the tests run on are named by ADR-0026 decision 22, not here (decision 5) (#346)
- **Amended:** 2026-12-22, the release workflow checks for an open `money-loss` issue before it builds (decision 14) (#214)
- **Amended:** 2026-12-23, by the owner's decision in chat on that date, a release is tagged only after a green run of the live Sandbox workflow on the release commit, started by hand (decision 15) ([#386](https://github.com/quiet-node/bagang/issues/386))
- **Amended:** 2026-12-25, by the owner's decision in chat on that date, tickets the release check names by number do not stop a release (decision 14) (#438)

## Context

The owner installs, starts, and upgrades the engine with an install script ([ADR-0015](0015-packaging-and-running.md)). This record settles where the script lives, what a release contains, how it is built, and which machines it is built for. Until 2026-12-08 it settled a Homebrew formula in a tap of the project's own; the facts checked for that choice are kept below.

The following was checked on 2026-12-05.

- **Homebrew's main list is closed to a new project.** It requires a stable release and a build from source. For software submitted by its own author it requires 225 stars, and it refuses a repository that is "less than 30 days old".
- **A tap is a formula list that a project keeps itself.** Litestream is installed from its own tap.
- **A formula can declare a service.** The formulae of Atuin, Ollama, Syncthing, and Tailscale each contain a `service` block, which is what `brew services start` runs.
- **The release generator dist does not fit.** Its documentation states that "the core Homebrew tap does not accept prebuilt binaries from third parties" and that it "Does not support creating a formula which builds from source". The formula it generates has no `service` block, and it does not notarize.
- **A program installed by a formula is not quarantined.** Programs installed by Homebrew formulae on the development Mac carry no `com.apple.quarantine` mark. Homebrew casks are quarantined.
- **Intel Macs.** Homebrew places macOS on Intel in its third and lowest support tier.
- **Signing.** An Apple Developer ID costs 99 US dollars a year. GitHub's artifact attestations record which workflow built a file and reach SLSA Build Level 2.
- **zoxide publishes prebuilt programs** from a workflow written by hand in its repository.

The following was checked on 2026-12-08, for the install script.

- **GitHub's latest release skips pre-releases.** `gh api repos/quiet-node/bagang/releases/latest` answers "Not Found" while `v0.0.1`, a pre-release, is the only release; the list of releases names it.
- **A file that `curl` downloads is not quarantined.** A file downloaded with `curl -fsSL` on the development Mac carries no `com.apple.quarantine` mark.

## Decision

1. **The install script, `install.sh`, lives in this repository,** and each release attaches it. There is no Homebrew formula, no tap, and no second repository. The owner decided this on 2026-12-08: "Can't we just do regular curl and install.sh script so and lateron when we have our domain we can just do curl then our domain with the install script? It will be simpler as well and industyr standard right? like curl https://bagang.dev/install.sh rather than the whole weird ass lengthy command if we have brew tap inside the repo, and I also am not a big fan of diverging repos." The script finds the newest release, or the version given to it, downloads the archive for the machine and its `.sha256` file, refuses to install when the checksum does not match, installs the program under the owner's home folder without administrator rights, and registers the service. Running it again is the upgrade.
2. **A release is a set of prebuilt programs** attached to a GitHub release, one archive for each target. A release whose tag starts with `v0.` is published as a GitHub pre-release; every other tag, `v1.0.0` and later, is a normal release. The workflow sets this from the tag (the owner's decision of 2026-12-08).
3. **Three targets are built:** `aarch64-apple-darwin`, `x86_64-unknown-linux-gnu`, and `aarch64-unknown-linux-gnu`. SQLite is built into each ([ADR-0011](0011-database-access.md)).
4. **Each archive has a `.sha256` file and a GitHub artifact attestation.** On the Free plan, GitHub offers artifact attestations only for public repositories; the repository is public since 2026-12-07 ([ADR-0019](0019-license-and-repository.md) decision 3).
5. **One workflow, written in the repository, builds a release** when a version tag is pushed. It builds with `--locked` ([ADR-0020](0020-code-layout-and-rust-tools.md)). It marks each build as a release build when it compiles it: the workflow sets `BAGANG_RELEASE_BUILD=1` at compile time, and the program reads it once in `main` with `option_env!` and passes it down as a bool. The build is a release build only when the value is exactly `1` (`option_env!("BAGANG_RELEASE_BUILD") == Some("1")`); any other value, or none, makes a development build. Only a build with that mark may use the default data folder and the default port; every other build, including one compiled locally with the release profile, refuses both ([ADR-0017](0017-data-folder-backups-and-upgrades.md) decision 17). Which systems the tests run on is set by [ADR-0026](0026-test-strategy-and-engineering-standards.md) decision 22.
6. **The install script registers the service** and marks it to be kept alive, as ADR-0015 requires: a launch agent on macOS and a systemd user unit on Linux.
7. **Nothing is updated by hand for a release.** The script finds the newest release through GitHub's list of releases, because GitHub's "latest release" skips pre-releases and every `v0.` release is one (decision 2); it reads the checksum from the release itself.
8. **The first release is made in the first sprint,** before any bank code, so that installation and upgrade are tested on real machines early ([product requirements](../prd/product-requirements.md), section 8). The release `v0.0.2` carries a schema change, so that an upgrade of an installed engine and its database is proven.
9. **A second ruleset protects version tags.** The owner, or the orchestrating session, creates a tag that starts a release. Any other session or agent never creates or pushes one. What must hold before the orchestrating session creates one, and who decides on releasing a version with known wrong numbers, is in [ADR-0021](0021-gates-and-harness-build-order.md) decision 16. The ruleset is on since 2026-12-07; repository admins may bypass it, so until the separate identity for agents exists, the rule is guidance in `CLAUDE.md` for agents ([ADR-0021](0021-gates-and-harness-build-order.md) decision 16).
10. **The release workflow refuses a tag whose commit is not on the default branch.** This check holds in any case.
11. **Every action in every workflow is pinned to a full commit hash,** and each workflow asks for the least permission it needs.
12. **The Linux programs are built on the oldest Ubuntu runner that GitHub still lists,** so that they link against an older C library and run on more systems. On 2026-12-08 that is Ubuntu 22.04: `ubuntu-22.04` builds `x86_64-unknown-linux-gnu`, and `ubuntu-22.04-arm` builds `aarch64-unknown-linux-gnu`. Each target is built natively on a runner of its own architecture, so the built-in SQLite needs no cross toolchain; `aarch64-apple-darwin` is built on `macos-latest`. The Linux programs need glibc 2.34 or later (Results). The agent that leads the work accepts that floor on 2026-12-08, with no musl target: Debian 11 is past its support, and Ubuntu 22.04 and later meet it. The install test on a clean Linux system ([#74](https://github.com/quiet-node/bagang/issues/74)) checks it, and a system there that the floor shuts out reopens the choice.
13. **The install command downloads the script and runs it:** `curl -fsSL https://raw.githubusercontent.com/quiet-node/bagang/main/install.sh | sh`. Once the domain of [#26](https://github.com/quiet-node/bagang/issues/26) exists it becomes `curl -fsSL https://bagang.dev/install.sh | sh`. The README and the tickets write these forms only.
14. **A release is refused while an issue with the label `money-loss` is open.** The label marks a ticket for a purchase that is counted wrong, or money that is lost or doubled, so a release never ships with a known money bug. The release workflow checks this before it builds anything: the job `money-loss` in `.github/workflows/release.yml` runs `.github/scripts/money_loss.py open`, which fails and names each such issue, and every build job needs that job. The only exceptions are the tickets the owner accepted, which that script names by number ([ADR-0026](0026-test-strategy-and-engineering-standards.md) decision 29, ticket #214).
15. **A release is tagged only after a green Sandbox run.** The owner or the agent that leads the work starts the live Sandbox workflow (`plaid-sandbox.yml`) on the default branch at the commit to release, and reads the result before the tag is pushed. A failed run stops the release until the cause is fixed and a run is green ([ADR-0013](0013-bank-client-and-connecting-a-bank.md) decision 4, ticket #386). The release workflow does not start or check the run.

## Alternatives considered

- **A Homebrew formula in a tap of the project's own,** the choice until 2026-12-08. It needs a second repository changed by hand for each release, and a long install command that names the tap; the owner replaced it with the install script (decision 1).
- **Homebrew's main list.** The project does not meet its conditions today. It is reconsidered when it does.
- **dist, or GoReleaser.** Each generates the workflow and the formula. dist's formula lacks the service block the engine needs, so the formula would be written by hand in any case, and the generator would remain as a tool to pin and to understand.
- **A formula in the tap that builds from source.** Every install and upgrade would compile the engine and would need the Rust compiler on the owner's machine.
- **A Homebrew cask.** A cask is quarantined by macOS, and it cannot declare the service.
- **An Intel Mac build in version 1.** A fourth target to build and to test, on a system Homebrew supports least.
- **Building the Linux programs on the newest runner.** The programs would need a newer C library than older systems have.
- **Statically linked Linux builds (musl).** They run on any Linux system, including those older than glibc 2.34. They are a further pair of targets, and the systems they would add are past their support (decision 12).
- **Signing and notarizing with an Apple Developer ID.** A yearly cost and an added step, for a warning that may not appear for a program that `curl` downloads. It is decided by the test in the open items.
- **A tool that opens release pull requests automatically.** The version changes rarely enough to be done by hand.

## Consequences

- The owner installs with one command that downloads the script from this repository and runs it (decision 13). Running the same command again upgrades.
- The script is run by the owner's shell as it is downloaded, so it is as trusted as this repository's default branch. The script checks each archive against its `.sha256` file before installing it. Both files come from the same release, so the check catches a corrupt or cut-off download, not a replaced release; the attestation of decision 4 is what shows which workflow built an archive.
- An owner with an Intel Mac cannot install version 1.
- A Linux system with a C library older than glibc 2.34, such as Debian 11, cannot run the Linux programs.
- The programs are not signed by Apple. A plain download through a browser is quarantined by macOS and may be refused until the owner allows it.
- An owner can verify a download with its checksum and its attestation.
- A release needs the owner or the orchestrating session, because no one else creates a version tag. The tag ruleset lets repository admins bypass it, and agents act under the owner's account, so until the separate identity for agents exists, the rule that no other session or agent creates or pushes a tag is guidance in `CLAUDE.md` ([ADR-0021](0021-gates-and-harness-build-order.md) decisions 16 and 21). The release workflow still refuses a tag whose commit is not on the default branch.

## Results

The first release, `v0.0.1`, checked on 2026-12-08.

- **The refusal of a tag outside the default branch.** The owner pushed the tag `v0.0.0-refusal-proof` on a commit outside the default branch, while the workflow held only that check ([#103](https://github.com/quiet-node/bagang/pull/103)). The run failed in that check with "The tag's commit a35cce62138e12afc291380aedfb492d9bf39cc8 is not on the default branch main, so it is not released", and no release was made. The check runs from the workflow file of the tagged commit, so a tag on a commit whose own workflow lacks it is not refused; the tag ruleset is what limits who pushes a tag (decision 9).
- **The release.** The owner pushed `v0.0.1` on `739a34d61d6658f45723f5a61bd113cf31c30d65`, a commit of the default branch. The release run succeeded and attached three archives, each with a `.sha256` file. The workflow then published releases as normal releases, so `v0.0.1` was marked a pre-release by hand; the workflow sets it from the next release on (decision 2). Each checksum matches, and `gh attestation verify <archive> --repo quiet-node/bagang --signer-workflow quiet-node/bagang/.github/workflows/release.yml --source-ref refs/tags/v0.0.1` succeeds for each archive.
- **The C library.** Both Linux runners report `ldd (Ubuntu GLIBC 2.35-0ubuntu3.18) 2.35`. The newest symbol version the two Linux programs need is `GLIBC_2.34` (`llvm-readobj --version-info`), so they need glibc 2.34 or later, and do not run on Debian 11, with glibc 2.31.
- **The release mark.** On a Mac, with `HOME` set to an empty test folder, the `v0.0.1` program from the release starts with no `BAGANG_DATA_DIR`, with `BAGANG_DATA_DIR` naming the default data folder, and with `settings.json` naming port 12507. The same commit, compiled locally with `cargo build --release --locked` and no mark, refuses all three, each with exit code 1: "a development build needs BAGANG_DATA_DIR", "the default data folder, which only a release build may use", and "only a release build may use port 12507".
- **The stored database.** The `v0.0.1` program from the release made `tests/upgrades/v0.0.1.sqlite3` from the test data that `tests/upgrades/README.md` lists. The upgrade test copies each stored database to a temporary folder and upgrades the copy ([ADR-0026](0026-test-strategy-and-engineering-standards.md) decision 7).
- **The install on a real Mac.** On 2026-12-08 the owner installed `v0.0.1` with the install script on an Apple Silicon Mac ([#110](https://github.com/quiet-node/bagang/pull/110)): the program ran as a launch agent and `bagang status` answered, and macOS showed no warning ("no warning from macOS", the owner). The script downloads with `curl`, which sets no quarantine mark, so no signing or notarization is needed for this way of installing.

## Open items

- When to add signing and notarization, and an Intel Mac build.
