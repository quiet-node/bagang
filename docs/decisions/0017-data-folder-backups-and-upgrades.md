# ADR-0017: Data folder, backups, and database upgrades

- **Status:** Accepted
- **Date:** 2026-12-03
- **Amended:** 2026-12-05, name of the data folder settled ([ADR-0018](0018-product-name.md))

## Context

The engine is a plain program that runs under the owner's account ([ADR-0015](0015-packaging-and-running.md)). It keeps one SQLite database, a file with the Plaid keys, and daily backups ([ADR-0007](0007-secret-storage.md), [ADR-0011](0011-database-access.md)). This record settles where those files live on the owner's machine and how the database is changed safely when a new version of the engine needs a different schema.

The following was checked on 2026-12-02 and 2026-12-03.

- **Each system has a standard folder for an application's data.** Apple's guidance is to use Application Support "to store all app data files except those associated with the user's documents". The XDG specification used on Linux sets the default to `$HOME/.local/share`.
- **Network and synced folders can damage a live database.** SQLite's documentation says that file locking has bugs on some filesystems and that this "is especially true of network filesystems". It also warns that a background copy made during a change "might contain some old and some new content, and thus be corrupt".
- **macOS needs one more setting for a save to reach the disk.** SQLite's documentation says of its full-flush setting that "The default value of the fullfsync flag is off. Only Mac OS X supports F_FULLFSYNC." On the development Mac a save took about 4 ms with it switched on.
- **A schema change in SQLite is all or nothing.** SQLite's documentation says that changes in one transaction "either occur completely or not at all", including after a power failure. On the development Mac, with SQLite 3.53.3, a change to a table, a new table, and a new version number were all undone together when the transaction was cancelled.
- **Upgrading in one transaction, with the version number, is established.** Signal's desktop application runs "as many migrations as possible in a single transaction". Mozilla's application-services and Cargo, both written in Rust with rusqlite, do the same with SQLite's built-in version number.
- **Refusing a newer database is established.** Signal raises an error when the stored version is above the highest it knows. Mozilla's code returns an incompatible-version error. Gitea reports that "you can not use the newer database for this old Gitea release".
- **Some applications back up by themselves before an upgrade.** Chrome's policy documentation says that "Following each major version update, Chrome will create a snapshot" of the user's data "for use in case of a later emergency version rollback", and keeps three. Jellyfin's release notes say "The upgrade will make a backup of your existing library.db file". Gitea and Nextcloud leave the backup to the owner, and Nextcloud warns that "Downgrading is not supported and risks corrupting your data".
- **A backup is quick.** On the development Mac, copying a database of 50,000 transactions (27 MB) took about 0.03 seconds, and one of 200,000 transactions (109 MB) about 0.1 seconds.

The following was checked on 2026-12-05, for the folder's name.

- **Command-line tools name their folder in lowercase.** uv uses `$HOME/.local/share/uv`, and Poetry uses `~/Library/Application Support/pypoetry`. Syncthing uses `Syncthing` on macOS and `syncthing` on Linux.

## Decision

### Where the data lives

1. **The data folder is the system's standard folder for application data.** On macOS it is inside `~/Library/Application Support`, and on Linux inside `~/.local/share`. The folder is named `bagang` on both systems: `~/Library/Application Support/bagang` and `~/.local/share/bagang`. It holds the database, the Plaid key file, the settings file, and the backups folder.
2. **Only the owner's account can open the data folder.**
3. **The data folder is never placed in a synced folder or on a network drive.**
4. **The backups folder sits inside the data folder by default.** The owner can point it at another disk. A finished backup file may be stored anywhere, including a synced folder, because nothing writes to it any more.
5. **A restore uses a backup file made by the engine.** A copy of the live database file is never used.
6. **On macOS the engine switches on SQLite's full-flush setting.** This completes the rule that a change is reported as saved only once it is on disk ([ADR-0011](0011-database-access.md)).

### Database upgrades

7. **The engine upgrades the database itself when it starts.** No separate command exists for it.
8. **An upgrade is one transaction.** Every schema change and the new version number are saved together, or none of them is.
9. **The engine makes a backup before an upgrade, without being asked.** It uses the same method as the daily backup and writes to the same backups folder. If the backup fails, the engine stops and changes nothing.
10. **An engine refuses a database that is newer than it knows.** It stops with a clear error.
11. **There is no code that reverses an upgrade.** To return to an earlier version, the owner restores the backup made before the upgrade.

## Alternatives considered

- **A folder chosen by Homebrew.** Homebrew offers its own folder for a service's data. The system's standard folder is the same for both ways of installing.
- **Leaving the macOS full-flush setting off.** A save would be acknowledged before it reached the disk, which decision 5 of ADR-0011 rules out.
- **No automatic backup before an upgrade, with a reminder in the documentation.** The transaction protects against a crash during an upgrade. It does not protect against a mistake in an upgrade that completes and leaves wrong data. An owner who forgot the backup would then have only the last daily backup.
- **A separate upgrade command the owner runs.** One more step to forget, with the server unusable until it is run.
- **Code that reverses each upgrade.** A second path that almost never runs and is therefore almost never tested.
- **Copying the database file aside and upgrading the copy.** The transaction already gives all or nothing, and the backup already keeps the earlier state.

## Consequences

- Every save on macOS waits for a full flush, measured at about 4 ms on the development Mac.
- Starting a new version takes slightly longer when the schema changes, by the time of one backup.
- Backups made before upgrades use space in the backups folder alongside the daily ones.
- After an upgrade, the earlier version of the engine cannot open the database. Changes made since the upgrade are lost if the owner restores the earlier backup.
- A copy of the whole data folder holds both the Plaid keys and the bank tokens, as recorded in ADR-0007.

## Open items

- How long a backup made before an upgrade is kept, and whether it counts toward the 14 daily backups.
- The save time on slow disks, to be measured.
- Whether the engine honors `XDG_DATA_HOME` on Linux. The specification lets that variable move the data folder, and a server started by Homebrew does not see a variable set in the owner's shell ([ADR-0016](0016-local-address-and-finding-the-engine.md)).
