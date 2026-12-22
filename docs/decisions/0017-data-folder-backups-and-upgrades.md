# ADR-0017: Data folder, backups, and database upgrades

- **Status:** Accepted
- **Date:** 2026-12-03
- **Amended:** 2026-12-05, name of the data folder settled ([ADR-0018](0018-product-name.md))
- **Amended:** 2026-12-06, backup method, restore, pre-upgrade backups, file checks, moving the data folder, its contents, and the port of a development build, a release build marked by the release workflow, no reuse of a backup before an upgrade and its name with the time, restore stops serving before its backup, restore refused during a sign-in, what a restore keeps connected ([foundation audit](../audit/2026-12-06-foundation-audit.md))
- **Amended:** 2026-12-06, the environment and the settings file read once in `main`, how a test gets its folder and its port (build-readiness audit)
- **Amended:** 2026-12-08, a finished backup is kept where no agent's tools reach (decision 4; readiness audit, finding SEC-3)
- **Amended:** 2026-12-08, the owner replaces Homebrew with an install script in this repository ([ADR-0022](0022-release-pipeline.md) decision 1, #11) (Alternatives, Consequences)
- **Amended:** 2026-12-11, restore asks before it loses a provider connection made after the backup, refuses with no terminal unless given `--yes`, and the server refuses a restore whose request does not accept each connection it loses (decision 15; #151)
- **Amended:** 2026-12-22, a key removed in the database a restore replaces stays removed; a key removed after the backup works again only where the replaced database holds no record of the removal, such as on a new machine (decision 15, Consequences; readiness audit, finding SEC-4; #314)
- **Amended:** 2026-12-22, a development build may call a local stand-in for Plaid, and a release build refuses the setting (decision 17; [#334](https://github.com/quiet-node/bagang/issues/334))

## Context

The engine is a plain program that runs under the owner's account ([ADR-0015](0015-packaging-and-running.md)). It keeps one SQLite database, a file with the Plaid keys, and daily backups ([ADR-0007](0007-secret-storage.md), [ADR-0011](0011-database-access.md)). This record settles where those files live on the owner's machine, how a backup is made and restored, and how the database is changed safely when a new version of the engine needs a different schema.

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

1. **The data folder is the system's standard folder for application data.** On macOS it is inside `~/Library/Application Support`, and on Linux inside `~/.local/share`. The folder is named `bagang` on both systems: `~/Library/Application Support/bagang` and `~/.local/share/bagang`. It holds the following:
   - The database, with SQLite's write-ahead files beside it ([ADR-0011](0011-database-access.md)).
   - The Plaid key file, which also records the Plaid environment the keys belong to ([ADR-0007](0007-secret-storage.md)).
   - The settings file `settings.json`, which holds the port ([ADR-0016](0016-local-address-and-finding-the-engine.md)) and the backups folder (decision 14). It never holds a key.
   - The backups folder, unless the owner points it elsewhere (decision 4).
   - A backup made before an upgrade, when the backups folder cannot be reached (decision 9).
   - `owner.sock`, the socket of the owner channel ([ADR-0010](0010-process-architecture.md)). The server refuses to start when the socket's path is 104 bytes or longer.
   - The `logs` folder, which holds the engine's log files, one file a day, the last 14 kept ([ADR-0003](0003-change-journal-and-undo.md)).
2. **Only the owner's account can open the data folder.** At every start the engine refuses to run if the data folder, the database, or the key file can be opened by another account.
3. **The data folder is never placed in a synced folder or on a network drive.**
4. **The backups folder sits inside the data folder by default.** The owner can point it at another disk through the settings file. A finished backup file may be stored anywhere that no agent's tools reach, including a synced folder, because nothing writes to it any more and it holds the whole database ([ADR-0005](0005-agent-keys.md) decision 9).
5. **A restore uses a backup file made by the engine.** A copy of the live database file is never used.
6. **On macOS the engine switches on both of SQLite's full-flush settings, `fullfsync` and `checkpoint_fullfsync`.** The first covers each save and the second covers the step that moves saved changes from the write-ahead file into the database. This completes the rule that a change is reported as saved only once it is on disk ([ADR-0011](0011-database-access.md)).

### Database upgrades

7. **The engine upgrades the database itself when it starts.** No separate command exists for it.
8. **An upgrade is one transaction.** Every schema change and the new version number are saved together, or none of them is.
9. **The engine makes a backup before an upgrade, without being asked.** It uses the same method and the same check as the daily backup (decision 13). The file is named with both versions, the one upgraded from and the one upgraded to, and the time it was made, and it is kept outside the 14 daily backups. A new backup is made before every upgrade, and an earlier one is never reused. The last 3 such backups are kept, so a server that fails and restarts cannot fill the disk. When the backups folder cannot be reached, this backup is written to the data folder instead, and `bagang status` reports that. If the backup fails, the engine stops and changes nothing.
10. **An engine refuses a database that is newer than it knows.** It does not use the database and reports a clear error. The server still opens the owner channel and accepts only status, which shows the error, and restore, so an older engine can restore the backup made before the upgrade.
11. **There is no code that reverses an upgrade.** To return to an earlier version, the owner installs it and restores the backup made before the upgrade (decision 15).
12. **Foreign key checks are switched off around the upgrade transaction.** The upgrade runner switches them off before the transaction begins, runs `PRAGMA foreign_key_check` before it commits, and switches them back on afterward. A violation found by the check cancels the upgrade. No table uses `ON DELETE CASCADE`, which matches the rule that nothing is erased.

### Backups and restore

13. **A backup is made with `VACUUM INTO`, checked, then renamed.** The engine writes the copy to a temporary name in the backups folder, checks it with `PRAGMA quick_check`, then renames it to its final name. Only then is the oldest of the 14 daily backups removed. The temporary name is unique to each backup, because `VACUUM INTO` refuses a file that already exists, and at every start the engine removes any temporary backup file left in the backups folder or the data folder. Every backup file, temporary or final, is created readable and writable by the owner's account only.
14. **The backups folder is a setting in `settings.json`.** When that folder cannot be reached, the daily backup fails and the owner's `bagang status` command reports it.
15. **Restore is an owner command carried out by the server.** The server checks the backup file and refuses one made by a newer version. When Plaid keys are stored, it also refuses a backup whose provider connections were made in a Plaid environment other than the one stored with the keys ([ADR-0023](0023-data-model-and-money-rules.md) decision 2). Restore is refused while a bank sign-in is waiting for its result ([ADR-0023](0023-data-model-and-money-rules.md) decision 3). The owner finishes or cancels the sign-in first, so a finished sign-in never writes its token into a database that is about to be replaced. Before it runs, the command names every provider connection made after the backup and not removed, and states that each is lost with its Trial slot; that each stays live at Plaid, and may keep being billed, because the restore never removes an Item at Plaid; that `bagang bank remove <id>` before the restore ends it at Plaid for good; and that the backup made before the restore still holds it, so restoring that file brings it back, but only while that file is kept: the last 3 backups made by restores are kept, so a file is removed once 3 newer ones replace it, and once it is gone the engine can neither bring the connection back nor remove it at Plaid. It never names a token or the provider's identifier. When the restore loses at least one such connection, the command asks one yes or no question on the terminal, whose default is no; anything but yes restores nothing. When standard input or standard error is not a terminal, it never asks, since the answer could not be read or nobody would see the question: it refuses, restores nothing, and names `--yes`, which answers the question in advance. A restore that loses no connection asks nothing. A connection already removed, with `bagang bank remove` or because the provider no longer knows it, is not named, asked about, or checked, since nothing of it is left live at Plaid. The question and the refusal go to standard error, and a refusal prints the `restore_loses_connections` envelope on standard output and exits 1 ([ADR-0025](0025-operation-contract.md) decision 7). The server enforces the same rule for any client: a restore request names the connections the owner accepts to lose, and the server refuses with `restore_loses_connections` a restore that would lose any other, checked after it stops serving, so a connection made after the owner read the list is never lost silently. The restore never removes an Item at Plaid itself, since that would close the way back through the backup made before the restore while that file is kept. The server then stops serving: it stops accepting requests, lets a running sync, import, or other scheduled job finish, and starts no new one. Only then does it back up the current database, replace the database file through a temporary file and a rename, remove the old write-ahead files, reopen the database, upgrade it if needed, and resume. No change reported as saved can fall between the backup and the replacement. The restore carries forward the keys of the database it replaces: a key removed there stays removed, a key the backup lacks no longer works, and a used name stays taken. When that database holds no record of a key's removal, as on a new machine, a key removed after the backup was made is active again. The server therefore lists every key that is active after the restore. A restore keeps a bank connected only if the connection existed when the backup was made and still exists at the provider. At the next sync the engine marks a connection the provider no longer knows as removed and reports it ([ADR-0013](0013-bank-client-and-connecting-a-bank.md) decision 13).

### Moving the data folder

16. **One variable, `BAGANG_DATA_DIR`, moves the data folder.** The server and the command-line tool both read it, and both read the port from the settings file in that folder. `XDG_DATA_HOME` is not honored in version 1. `main` reads the environment and `settings.json` once and passes one settings value down; library code never reads an environment variable.
17. **Only a release build may use the default data folder and the default port.** A release build is one made by the release workflow from a version tag; the workflow marks the build when it compiles it ([ADR-0022](0022-release-pipeline.md) decision 5). Every other build is a development build, whatever its profile, including one compiled locally with the release profile, `cargo build --release`, or `cargo install`. A development build refuses both defaults. It runs only against a folder named by `BAGANG_DATA_DIR`, so a schema change on a branch never upgrades the owner's real database. It starts only when `settings.json` in that folder names a port other than 12507, so a development server or command-line tool never reaches the owner's real server. Only a development build may call a local stand-in for Plaid in place of Plaid. The field `plaid_stand_in` in `settings.json` names it, for example `"plaid_stand_in": "127.0.0.1:9000"`. The Plaid keys and access tokens are sent there, so the value must be a loopback IP address with a port other than 12507, the port of the owner's real server: a host name, `localhost` included, and any other address stop the program at startup, the calls use no proxy, and a redirect is not followed. A release build that finds the field refuses to start.
18. **Tests use a temporary folder and a port of their own.** The program reads `BAGANG_DATA_DIR` only in `main` and passes the folder down (decision 16). A test passes a temporary folder directly, or sets the variable on a child process with `Command::env`, never `std::env::set_var`. A test writes port 0 to `settings.json`, which asks the operating system for a free port, and reads back the address the server reports it bound ([ADR-0016](0016-local-address-and-finding-the-engine.md) decision 3).

## Alternatives considered

- **A folder chosen by Homebrew.** Homebrew offers its own folder for a service's data. The system's standard folder is the same for both ways of installing.
- **Leaving the macOS full-flush setting off.** A save would be acknowledged before it reached the disk, which decision 5 of ADR-0011 rules out.
- **No automatic backup before an upgrade, with a reminder in the documentation.** The transaction protects against a crash during an upgrade. It does not protect against a mistake in an upgrade that completes and leaves wrong data. An owner who forgot the backup would then have only the last daily backup.
- **A separate upgrade command the owner runs.** One more step to forget, with the server unusable until it is run.
- **Code that reverses each upgrade.** A second path that almost never runs and is therefore almost never tested.
- **Copying the database file aside and upgrading the copy.** The transaction already gives all or nothing, and the backup already keeps the earlier state.
- **A new backup at every start that needs an upgrade, kept among the daily ones.** This was the first design. An upgrade that fails under a service manager that restarts the server would make a new backup at every restart, fill the disk, and push the daily backups out. Keeping these backups apart from the daily ones, and only the last 3 of them, removes that.
- **Reusing a checked backup made before an earlier attempt at the same upgrade.** This was an earlier choice, so that a server that fails and restarts would not make a new backup each time. A reused backup could be older than the data it was meant to protect. Keeping only the last 3 already bounds the disk.
- **Writing the backup before an upgrade only to the backups folder.** This was the first design. A backups folder on a disk that is not attached would block every start after an upgrade.
- **Honoring `XDG_DATA_HOME` on Linux.** The specification lets that variable move the data folder, but a server started by the service manager does not see a variable set in the owner's shell ([ADR-0016](0016-local-address-and-finding-the-engine.md)), so the tool and the server could disagree about the folder. One variable of the engine's own, read the same way on both systems, is simpler.
- **Leaving foreign key checks on during an upgrade.** They conflict with an upgrade made in one transaction. Checking once before the commit keeps the guarantee without the conflict.

## Consequences

- Every save on macOS waits for a full flush, measured at about 4 ms on the development Mac. The flush on checkpoints runs off the path of a save, so it adds little to that time.
- Starting a new version takes slightly longer when the schema changes, by the time of one backup.
- The backups folder holds up to 17 files: the 14 daily backups and the last 3 made before upgrades.
- After an upgrade, the earlier version of the engine cannot open the database. Changes made since the upgrade are lost if the owner restores the earlier backup.
- A restore on a new machine brings back every key that was removed after the backup was made, because the database it replaces holds no record of the removal. The owner removes those keys again from the list the server shows. A key made after the backup no longer works after any restore.
- A copy of the whole data folder, including a backup of the whole machine made by the operating system, holds both the Plaid keys and the bank tokens, as recorded in ADR-0007.
- A finished backup stored in a synced folder gives that folder's provider the full transaction history and the bank tokens, unencrypted.
- A server started by the service manager does not see `BAGANG_DATA_DIR` set in the owner's shell, so the installed service keeps the default data folder. The variable serves development, tests, and a server started by hand.
- A development build, including one compiled locally with the release profile, needs `BAGANG_DATA_DIR` before it starts, and a `settings.json` in that folder that names a port other than 12507.

## Open items

- The save time on slow disks, to be measured.
