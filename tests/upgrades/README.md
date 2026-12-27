# Stored databases

Each release adds `v<version>.sqlite3`: a database made by that version from test data only ([ADR-0026](../../docs/decisions/0026-test-strategy-and-engineering-standards.md) decision 7). The test `the_stored_database_of_every_release_upgrades_to_the_current_schema` in `tests/engine/upgrades.rs` copies each one to a temporary data folder, starts the engine on the copy, and checks that the copy reaches the newest schema with its keys and journal kept.

A stored database is never edited after it is added.

## Test data

Every stored database begins with the same test data, made against an empty data folder of its own (`chmod 700`, `settings.json` naming a port other than 12507), with `bagang serve` running:

1. `bagang key create sorter-agent --kind sorter`
2. `bagang key create reader-agent --kind read-only`
3. `bagang key create full-agent --kind full`
4. `bagang key create category-agent --kind full`
5. With the key from step 4 in `BAGANG_API_KEY`: `bagang category create "Coffee shops" --kind spending`
6. With the same key: `bagang category create "Side gigs" --kind income`
7. `bagang key remove 2`, which removes `reader-agent`.

The engine is then stopped with SIGTERM, so it closes the database and leaves no `-wal` file, and `bagang.db` is copied to `tests/upgrades/v<version>.sqlite3`. The keys are stored only as hashes, and the keys printed in steps 1 to 4 are thrown away.

Every stored database begins with exactly this data, so one test checks them all: the first four keys and the first seven journal entries. A later release that needs more test data adds steps after these, and its own checks to the test, without changing what older databases must hold.

## Bank data, from v0.0.3 on

After the steps above, and before the engine is stopped for the last time, the database gets one made-up bank connection:

8. `bagang bank keys` with made-up keys, and `bagang bank connect`: one connection, "Placeholder Bank", with the accounts Checking and Credit Card.
9. The engine is restarted, so it reads the bank at once. The bank reports, in two pages: five posted purchases, one of them a refund and two of them equal; one pending purchase; and one with three decimal places, which the engine refuses.
10. With the key from step 1 in `BAGANG_API_KEY`: `bagang classify 1 --category 1 --only-this`, which puts the purchase at the grocery store in Groceries.

Every identifier and token of the bank is a placeholder. The test `the_bank_data_of_v0_0_3_is_the_same_after_an_upgrade` in `tests/engine/upgrades.rs` checks the exact values.

The bank is a stand-in for Plaid on the loopback address, and only a development build may be pointed at one. A released program reads real banks only, and real bank data never goes into the repository. So from v0.0.3 on, a development build of the tagged commit makes the file, and its engine code is that of the release.

## Making the file of a release

`tests/engine/stored_database.rs` runs all the steps. On the tagged commit:

```sh
BAGANG_STORED_DATABASE=tests/upgrades/v<version>.sqlite3 cargo test --locked --test engine -- --ignored --exact stored_database::makes_the_stored_database_of_a_release
```

It never replaces a file. Two runs give the same content, apart from times, the hashes of the new keys, and the query statistics SQLite keeps for itself.

The stored database for v0.0.3 was made from commit `d3867646fd76bbac970f788a69bbb59343a68c50` with only files under `tests/` added. `src/`, `Cargo.toml`, and `Cargo.lock` are the same there as in commit `8749e566c87f595a25ac258b7e665513a80dd9f2`, chosen for the release, so the program is the same.
