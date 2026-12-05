# ADR-0002: SQLite as the version 1 database

- **Status:** Accepted
- **Date:** 2026-11-30
- **Amended:** 2026-12-03, version 1 is a plain program and not a container ([ADR-0015](0015-packaging-and-running.md))

## Context

The engine is self-hosted by one household and must be light to run. It stores accounts, transactions, categories, and a record of agent actions. A heavy user with 20 accounts and 300 transactions per account each month produces about 1.4 million transactions in 20 years, on the order of 700 MB. Only the engine server reads and writes the data; clients never open the database.

## Decision

Use SQLite, embedded in the engine server, as the only database in version 1. All storage access goes through one storage boundary inside the engine so that a second backend can be added without changing domain logic.

## Alternatives considered

- **PostgreSQL.** Suited to many concurrent writers and multi-tenant hosting. Rejected for version 1 because every self-hoster would run a second container, manage a database credential, use export commands for backups, and perform migrations on major upgrades, to solve a scale problem this workload does not have.

## Consequences

- Deployment is a single program with one data file. Backup is a file copy made through the engine.
- There is one writer process, which matches the rule that the engine server owns the data.
- A hosted, multi-customer offering may need a different backend. That work is deferred until such an offering is built and is limited to the storage boundary.
