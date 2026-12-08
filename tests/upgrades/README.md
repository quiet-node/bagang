# Stored databases

Each release adds `v<version>.sqlite3`: a database made by that released program from test data only ([ADR-0026](../../docs/decisions/0026-test-strategy-and-engineering-standards.md) decision 7). The test `the_stored_database_of_every_release_upgrades_to_the_current_schema` in `tests/engine/upgrades.rs` copies each one to a temporary data folder, starts the engine on the copy, and checks that the copy reaches the newest schema with its keys and journal kept.

A stored database is never edited after it is added.

## Test data

Every stored database holds the same test data, made with the released program against an empty data folder of its own (`chmod 700`, `settings.json` naming a port other than 12507), with `bagang serve` running:

1. `bagang key create sorter-agent --kind sorter`
2. `bagang key create reader-agent --kind read-only`
3. `bagang key create full-agent --kind full`
4. `bagang key create category-agent --kind full`
5. With the key from step 4 in `BAGANG_API_KEY`: `bagang category create "Coffee shops" --kind spending`
6. With the same key: `bagang category create "Side gigs" --kind income`
7. `bagang key remove 2`, which removes `reader-agent`.

Then stop the engine with SIGTERM, so it closes the database and leaves no `-wal` file, and copy `bagang.db` to `tests/upgrades/v<version>.sqlite3`. The keys are stored only as hashes, and the keys printed in steps 1 to 4 are thrown away.

Every stored database begins with exactly this data, so one test checks them all: the first four keys and the first seven journal entries. A later release that needs more test data adds steps after these, and its own checks to the test, without changing what older databases must hold.
