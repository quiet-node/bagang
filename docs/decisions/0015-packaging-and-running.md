# ADR-0015: Packaging and running: a plain program, installed with an install script

- **Status:** Accepted
- **Date:** 2026-12-03
- **Amended:** 2026-12-06, the formula lives in the project's own tap, and the Mac build is for Apple Silicon only ([ADR-0022](0022-release-pipeline.md))
- **Amended:** 2026-12-06, restart delay and exit codes, lingering on Linux, one job at a time, the bank poll every 4 hours, a failed job retried after 15 minutes ([foundation audit](../audit/2026-12-06-foundation-audit.md))
- **Amended:** 2026-12-06, the repository is private until the project is open sourced, so the binding merge gate is deferred and the merge rules are guidance until then ([ADR-0019](0019-license-and-repository.md))
- **Amended:** 2026-12-08, the repository is public: the formula downloads a release archive with no token, so that open item is closed (readiness audit, findings DEP-03 and F2)
- **Amended:** 2026-12-08, the owner replaces Homebrew with an install script in this repository, which writes the service itself (decisions 4 and 5, Consequences, open items; [ADR-0022](0022-release-pipeline.md) decision 1, #11)
- **Amended:** 2026-12-08, the install on a real Mac showed no warning from macOS, which closes that open item (Consequences, open items; #11)

## Context

The engine is one program with an always-on server ([ADR-0010](0010-process-architecture.md)). Version 1 serves agents on the same machine. This record settles how the program is delivered to the owner's machine, which account it runs under, how it is kept running, and what it does when the machine sleeps. The vision had described the engine as a containerized service.

The following was checked on 2026-12-02 and 2026-12-03.

- **The program is needed on the host in any case.** Agents use the command-line tool, which is the same program as the server. A container would hold a second copy of it.
- **On a Mac, Docker runs inside a virtual machine.** Docker Desktop's memory limit for that machine "Defaults to 50% of your host's memory". A report in Docker's issue tracker, updated on 2026-10-24, describes SQLite losing saved changes on a folder shared from a Mac into a container. Whether a save reaches the disk through that layer has not been proven.
- **A container adds no separation on a Mac.** Docker Desktop for Mac "is run as an unprivileged user", so any program of that user can control its containers.
- **A container publishes ports widely unless told otherwise.** Docker's documentation states that "Publishing container ports is insecure by default".
- **Comparable tools run as plain programs.** Ollama and Syncthing are both installed with Homebrew, and each formula declares a service that Homebrew keeps running.
- **Homebrew keeps a service running.** `brew services start` will "Start the service formula immediately and register it to launch at login". The system's service manager restarts a service that is marked to be kept alive.
- **A Rust timer does not count sleep on a Mac.** Rust's monotonic clock on macOS reads `CLOCK_UPTIME_RAW`, which according to the system's manual "does not increment while the system is asleep".
- **System schedulers catch up after sleep.** The macOS service manager's manual says of calendar jobs that it "will start the job the next time the computer wakes up", and that several missed runs "will be coalesced into one event upon wake from sleep". systemd timers have a setting under which a missed job "is triggered immediately" when the timer becomes active again.
- **Plaid loses nothing when a poll is late.** It returns every change since the bookmark the engine holds ([ADR-0013](0013-bank-client-and-connecting-a-bank.md)).

## Decision

1. **Version 1 is a plain program that runs directly on the owner's machine.** It is not delivered as a container.
2. **macOS and Linux are supported.** Windows is not supported in version 1. On a Mac, version 1 is built for Apple Silicon only ([ADR-0022](0022-release-pipeline.md)).
3. **The engine runs under the owner's own account.**
4. **An install script is the way to install, start, and upgrade.** The owner runs one command that downloads `install.sh` from this repository and runs it ([ADR-0022](0022-release-pipeline.md) decisions 1 and 13). The script installs the program in `~/.local/bin` without administrator rights, registers the service, and starts it. Running it again is the upgrade: it replaces the program and leaves a running server alone, printing the command that restarts it ([ADR-0016](0016-local-address-and-finding-the-engine.md) decision 13). The README gives the steps that remove it. A plain download from the project's releases remains possible, without the service.
5. **The server starts when the owner logs in and stays running.** The service is a launch agent on macOS and a systemd user unit on Linux, each marked to be started again when the engine exits with a non-zero code. On Linux the unit sets a restart delay of 10 seconds, so a failure that repeats, such as a port that is taken, is retried at spaced intervals. On a Mac the system's own default throttle of 10 seconds between starts applies. The engine exits with a non-zero code on every fatal path and exits with zero only when the owner stops it on purpose, so the service manager starts it again after a failure. On Linux the service stops at the last logout unless the owner has run `loginctl enable-linger <user>`; the installation instructions give that step.
6. **The engine never keeps the machine awake and never wakes it.**
7. **Scheduled jobs are run by a check against the real clock.** About once a minute the engine compares the time each job was last done with the current time, and runs a job that is due. One job runs at a time. A last-run time that lies in the future counts as due, so a clock set back does not stop a job. This covers the bank poll, which is due every 4 hours, every 2 minutes while a connection's history is loading, and at once when a connect or a repair finishes, and the daily backup. A job that fell due while the machine slept runs once after it wakes.
8. **A scheduled job that fails is tried again after 15 minutes.** It is due again 15 minutes after it failed, not at the next check. No other retry mechanism exists for it. The bank poll then syncs only the connections that are due (ADR-0013 decision 8), so a retry syncs the failed connection and any other that is due by then, and never one that is not due. The bank poll is the exception to the 15 minutes: whether a connection failed or not, it runs again when its first connection is due. That is at most 15 minutes after a connection failed, unless the failed connection waits for the owner's repair.

## Alternatives considered

- **A container as the only delivery.** The reasons in the context: a second copy of the program, a virtual machine on a Mac, unproven durability through it, and no added separation there.
- **A container and a plain program together in version 1.** Two ways to install, each to be tested and documented, for a version that serves one machine.
- **A separate account for the engine in version 1.** It would keep the owner's ordinary programs away from the engine's files. It needs administrator rights to set up and a different installation on each system. It is placed on the roadmap.
- **Homebrew, which writes the service definition for both macOS and Linux.** The choice until 2026-12-08. It needs a formula in a tap kept in a second repository, changed by hand for each release; the owner replaced it with the install script ([ADR-0022](0022-release-pipeline.md) decision 1).
- **One long timer for each job.** On a Mac it would count only the time the machine is awake, and a daily job would drift by days.
- **Jobs started by the system's own scheduler.** A second moving part that differs on each system, and a second process that would need the database.
- **Trying a failed job again at the next check.** The job would run about once a minute while the bank or the disk keeps failing. A wait of 15 minutes replaced it.
- **Listening for the system's wake notification.** Code specific to each system, for a result the clock check already gives.

## Consequences

- The vision's wording changes from a containerized service to one small program.
- macOS shows no warning when the install script installs the program, as the owner's install on 2026-12-08 showed ([ADR-0022](0022-release-pipeline.md), Results), so the program needs no signing or notarization for this way of installing.
- A program running under the owner's account can reach the engine's files and its owner channel. This is the limit already recorded in [ADR-0010](0010-process-architecture.md).
- The install script does not restart a running server when it upgrades the program. It prints the restart command; the owner restarts the server, and the engine detects the difference until then ([ADR-0016](0016-local-address-and-finding-the-engine.md)).
- The server is not running until the owner has logged in.
- A job can start up to a minute after it falls due.
- On Linux the service stops at the last logout unless lingering is on. An owner who reaches a Linux machine only over SSH needs the step in decision 5.
- The restart behavior is not the same on the two systems. The unit's restart delay is applied on Linux. A Mac keeps its own throttle.
- A container image is still needed for the remote interface. It is built with that work.

## Open items

- A check on a Linux machine with systemd and a real login session, in the first sprint: occupy port 12507 and confirm that the retries are spaced and that the server recovers when the port is free; then log out and log in and confirm the state of the service.
- Placed on the roadmap: a container image together with the remote interface, and a setup that runs the engine under a separate account.
