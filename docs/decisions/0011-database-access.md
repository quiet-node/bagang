# ADR-0011: Database access: rusqlite, durable commits, one writer and read-only readers

- **Status:** Accepted
- **Date:** 2026-12-02
- **Amended:** 2026-12-03, full flush on macOS and the upgrade procedure settled in [ADR-0017](0017-data-folder-backups-and-upgrades.md)
- **Amended:** 2026-12-06, backup by `VACUUM INTO`, optimize on the write connection only, decision 7 withdrawn, a panic ends the process ([foundation audit](../audit/2026-12-06-foundation-audit.md))
- **Amended:** 2026-12-06, how work reaches the database threads settled, the number of read connections kept in a named constant, a restore reopens every connection (build-readiness audit)

## Context

SQLite is the database ([ADR-0002](0002-sqlite-storage.md)) and one server process is the only program that opens it ([ADR-0010](0010-process-architecture.md)). This record settles which Rust library the server uses to talk to SQLite, how the database is configured, and how concurrent requests take turns.

The following was checked on 2026-12-02.

- **Two libraries lead.** rusqlite 0.43.0 is a thin binding that compiles SQLite 3.54.1 into the program. Cargo, Deno, Mozilla's application-services, and Nushell use it. sqlx 0.9.1 is a larger asynchronous toolkit. OpenAI Codex, Goose, Atuin, and Tauri's SQL plugin use it with SQLite.
- **Speed.** rusqlite is faster per call than sqlx, because sqlx sends every statement to a worker thread and back. Atuin uses sqlx and moved its heavy write path to rusqlite, noting that with sqlx "each statement is a round trip to its connection's worker thread, which cost more than the statements themselves".
- **Interrupted changes.** When a sqlx transaction is dropped, a rollback is queued for later. An open sqlx issue reports that "A failed or cancelled nested begin() rolls back the enclosing transaction".
- **SQLite fixes.** sqlx limits which version of the SQLite binding it accepts. OpenAI Codex patches sqlx by hand to obtain a SQLite release that fixes a corruption bug and RUSTSEC-2026-0459. rusqlite and the SQLite binding are maintained in the same project.
- **Checking SQL at build time.** sqlx can refuse to build when a query does not match the database. OpenAI Codex configures sqlx without that feature, stating that it does "not need query macros".
- **Durability.** SQLite's documentation says that in its write-ahead mode the NORMAL setting "provides the best balance between performance and safety for most applications" and that a committed change "might roll back following a power loss or system crash". The FULL setting is durable. Vaultwarden, OpenAI Codex, and Home Assistant use NORMAL. Signal's desktop application uses FULL.
- **Cost of durability.** Measured on a development Mac with SQLite 3.53.3, saving 50 rows in one transaction took about 0.05 ms with NORMAL, about 0.1 ms with FULL, and about 4 ms with FULL and a forced flush to the disk.
- **Concurrency.** SQLite's documentation says that in write-ahead mode "readers do not block writers and a writer does not block readers", and that there is one writer at a time. This holds across separate connections. Deno's cache and Mozilla's storage share one connection. PocketBase and Atuin separate one writer from several readers.
- **Common practice.** Foreign key checks are "disabled by default" in SQLite and are enabled per connection. SQLite advises long-running programs to run its optimize command when a connection opens and again about once a day. Cargo and Mozilla record the schema version in SQLite's built-in version number and upgrade the schema at startup.

## Decision

1. **The engine uses rusqlite with SQLite compiled in.** Every installation runs the same SQLite version.
2. **Database work runs on its own threads.** It never runs on the threads that serve requests. This code is written in the project, with no pool library. One dedicated `std::thread` owns the write connection and takes jobs over a channel. Each job replies on a oneshot channel. A dropped reply receiver never cancels a job. Read connections follow the same pattern, except that the reader threads take jobs from one shared queue, so a free reader takes the next read.
3. **One connection writes.** A small, fixed number of read-only connections, kept in a named constant, serve reads, and the database itself refuses a write on them. A restore ([ADR-0017](0017-data-folder-backups-and-upgrades.md) decision 15) reopens every connection, the read connections included. The daily backup uses a connection of its own, with `VACUUM INTO`. One setup function configures every connection, and applies only the settings that are valid on a read-only connection; SQLite's optimize command is not one of them, because it fails on a read-only connection.
4. **Each change is one transaction on the write connection.** It takes the write lock when it begins and runs to completion whether or not the caller is still connected.
5. **A change is reported as saved only once it is on disk.** The engine uses SQLite's FULL setting. On macOS it also switches on SQLite's two full-flush settings, one for saves and one for checkpoints, without which FULL does not force data onto the disk there. They are set out in [ADR-0017](0017-data-folder-backups-and-upgrades.md) decision 6.
6. **Standard settings.** Write-ahead mode is on. Foreign key checks are on. Tables are strict about column types. The schema version is kept in SQLite's built-in version number, and the engine upgrades the schema at startup with an upgrade runner, as set out in [ADR-0017](0017-data-folder-backups-and-upgrades.md), including how foreign key checks are handled during an upgrade. The engine runs SQLite's optimize command on the write connection only: with the full analysis option when it opens the database, and plainly once a day.
7. **Withdrawn.** It said that long jobs save in small batches. A sync or an import is now one write transaction ([ADR-0013](0013-bank-client-and-connecting-a-bank.md), [ADR-0024](0024-file-import.md)). The number stays so that other records can still cite it.
8. **Every SQL statement is checked by a test against the real schema.** This replaces checking at build time.
9. **Other tuning settings stay at their defaults** until measurements on real data show a need.
10. **A panic ends the process.** A panic on a database thread never leaves a server that is alive but cannot save. The service manager restarts the engine. See [ADR-0026](0026-test-strategy-and-engineering-standards.md).

## Alternatives considered

- **sqlx.** Slower per call, as described above, an open defect in how cancelled work is rolled back, and SQLite fixes that arrive only when sqlx allows the newer binding. Its build-time checking is its main advantage, and it is weakest on SQLite; the largest projects that use it with SQLite leave it off.
- **Diesel.** It adds a query language and a schema file. The engine's queries do not need them.
- **SeaORM.** Two layers over SQLite, an object mapper on top of sqlx.
- **A hand-written wrapper over the SQLite C library.** Zed does this. It would repeat what rusqlite already provides.
- **Turso's rewrite of SQLite in Rust.** It has not reached version 1.0 and has open reports of data loss.
- **Embedded key-value stores.** No SQL, so every query would be written by hand.
- **The NORMAL durability setting.** The common choice, and enough for most applications. The engine holds bank access tokens that cannot be recreated on Plaid's Trial plan ([ADR-0007](0007-secret-storage.md)), and the measured cost of FULL is a few milliseconds for each save.
- **One connection for all work.** Simpler. A read would still wait behind every write.
- **Long jobs that save in small batches** (decision 7 as first written). An interrupted import would lose little, but pages of one provider update stored before the bookmark moved could leave a transaction that the provider added and then removed, counted forever. One write transaction for a whole sync or import removes that case.

## Consequences

- SQL mistakes are found when tests run, not when the program is built. The rule in decision 8 has to be kept.
- A change must read whatever it depends on inside its own transaction on the write connection, because a read connection shows only what was committed before its read began.
- Reads do not wait for writes or for the backup.
- A backup is written to a temporary name, checked with SQLite's quick check, and then renamed. The rotation is set out in [ADR-0017](0017-data-folder-backups-and-upgrades.md).
- Every connection must receive the same setup. A setting missed on one connection would make it behave differently.
- rusqlite is before version 1.0 and has one main maintainer. Upgrades are deliberate. sqlx has the same maintainer risk.
- Each save waits for the disk. The wait was a few milliseconds on a development Mac and has to be measured on slower disks.

## Open items

- The number of read connections, set by measurement.
- Whether the code that upgrades the schema is written in the project or taken from a small library.
- The save time on slow disks.
