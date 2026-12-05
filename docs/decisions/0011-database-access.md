# ADR-0011: Database access: rusqlite, durable commits, one writer and read-only readers

- **Status:** Accepted
- **Date:** 2026-12-02
- **Amended:** 2026-12-03, full flush on macOS and the upgrade procedure settled in [ADR-0017](0017-data-folder-backups-and-upgrades.md)

## Context

SQLite is the database ([ADR-0002](0002-sqlite-storage.md)) and one server process is the only program that opens it ([ADR-0010](0010-process-architecture.md)). This record settles which Rust library the server uses to talk to SQLite, how the database is configured, and how concurrent requests take turns.

The following was checked on 2026-12-02.

- **Two libraries lead.** rusqlite 0.43.0 is a thin binding that compiles SQLite 3.54.1 into the program. Cargo, Deno, Mozilla's application-services, and Nushell use it. sqlx 0.9.1 is a larger asynchronous toolkit. OpenAI Codex, Goose, Atuin, and Tauri's SQL plugin use it with SQLite.
- **Speed.** In the Diesel project's benchmark run of 2026-12-02, reading 10,000 rows took 1.9 ms with rusqlite and 21.6 ms with sqlx, and reading one row took 0.5 microseconds and 24 microseconds. Atuin uses sqlx and moved its heavy write path to rusqlite, noting that with sqlx "each statement is a round trip to its connection's worker thread, which cost more than the statements themselves".
- **Interrupted changes.** When a sqlx transaction is dropped, a rollback is queued for later. An open sqlx issue reports that "A failed or cancelled nested begin() rolls back the enclosing transaction".
- **SQLite fixes.** sqlx limits which version of the SQLite binding it accepts. OpenAI Codex patches sqlx by hand to obtain a SQLite release that fixes a corruption bug and RUSTSEC-2026-0459. rusqlite and the SQLite binding are maintained in the same project.
- **Checking SQL at build time.** sqlx can refuse to build when a query does not match the database. OpenAI Codex configures sqlx without that feature, stating that it does "not need query macros".
- **Durability.** SQLite's documentation says that in its write-ahead mode the NORMAL setting "provides the best balance between performance and safety for most applications" and that a committed change "might roll back following a power loss or system crash". The FULL setting is durable. Vaultwarden, OpenAI Codex, and Home Assistant use NORMAL. Signal's desktop application uses FULL.
- **Cost of durability.** Measured on a development Mac with SQLite 3.53.3, saving a batch of 50 rows took about 0.05 ms with NORMAL, about 0.1 ms with FULL, and about 4 ms with FULL and a forced flush to the disk.
- **Concurrency.** SQLite's documentation says that in write-ahead mode "readers do not block writers and a writer does not block readers", and that there is one writer at a time. This holds across separate connections. Deno's cache and Mozilla's storage share one connection. PocketBase and Atuin separate one writer from several readers.
- **Common practice.** Foreign key checks are "disabled by default" in SQLite and are enabled per connection. SQLite advises long-running programs to run its optimize command when a connection opens and again about once a day. Cargo and Mozilla record the schema version in SQLite's built-in version number and upgrade the schema at startup.

## Decision

1. **The engine uses rusqlite with SQLite compiled in.** Every installation runs the same SQLite version.
2. **Database work runs on its own threads.** It never runs on the threads that serve requests.
3. **One connection writes.** A small, fixed number of read-only connections serve reads, and the database itself refuses a write on them. The daily backup uses a connection of its own. One setup function configures every connection.
4. **Each change is one transaction on the write connection.** It takes the write lock when it begins and runs to completion whether or not the caller is still connected.
5. **A change is reported as saved only once it is on disk.** The engine uses SQLite's FULL setting. On macOS it also switches on SQLite's full-flush setting, without which FULL does not force data onto the disk there.
6. **Standard settings.** Write-ahead mode is on. Foreign key checks are on. Tables are strict about column types. The schema version is kept in SQLite's built-in version number, and the engine upgrades the schema at startup, as set out in ADR-0017. The engine runs SQLite's optimize command when it opens the database and once a day.
7. **Long jobs save in small batches.** An interrupted import loses little, and other changes get a turn between batches.
8. **Every SQL statement is checked by a test against the real schema.** This replaces checking at build time.
9. **Other tuning settings stay at their defaults** until measurements on real data show a need.

## Alternatives considered

- **sqlx.** Slower in the measurements above, an open defect in how cancelled work is rolled back, and SQLite fixes that arrive only when sqlx allows the newer binding. Its build-time checking is its main advantage, and it is weakest on SQLite; the largest projects that use it with SQLite leave it off.
- **Diesel.** It adds a query language and a schema file. The engine's queries do not need them.
- **SeaORM.** Two layers over SQLite, an object mapper on top of sqlx.
- **A hand-written wrapper over the SQLite C library.** Zed does this. It would repeat what rusqlite already provides.
- **Turso's rewrite of SQLite in Rust.** It has not reached version 1.0 and has open reports of data loss.
- **Embedded key-value stores.** No SQL, so every query would be written by hand.
- **The NORMAL durability setting.** The common choice, and enough for most applications. The engine holds bank access tokens that cannot be recreated on Plaid's Trial plan ([ADR-0007](0007-secret-storage.md)), and the measured cost of FULL is a few milliseconds for each save.
- **One connection for all work.** Simpler, and long jobs saved in batches would keep waits short. A read would still wait behind every write, and the daily backup would pause all requests while it copies the database.

## Consequences

- SQL mistakes are found when tests run, not when the program is built. The rule in decision 8 has to be kept.
- A change must read whatever it depends on inside its own transaction on the write connection, because a read connection shows only what was committed before its read began.
- Reads do not wait for writes or for the backup.
- Every connection must receive the same setup. A setting missed on one connection would make it behave differently.
- rusqlite is before version 1.0 and has one main maintainer. Upgrades are deliberate. sqlx has the same maintainer risk.
- Each save waits for the disk. The wait was a few milliseconds on a development Mac and has to be measured on slower disks.

## Open items

- The number of read connections, set by measurement.
- Whether the code that passes work to the database threads, and the code that upgrades the schema, are written in the project or taken from small libraries.
- The save time on slow disks.
