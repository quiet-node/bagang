# ADR-0007: Secret storage for bank access

- **Status:** Accepted
- **Date:** 2026-12-01
- **Amended:** 2026-12-03, version 1 is a plain program that runs under the owner's account ([ADR-0015](0015-packaging-and-running.md))
- **Amended:** 2026-12-06, backup method and folder, restore, agent keys and logs never shown, Plaid environment stored with the keys, backup and restore steps kept in ADR-0017 only, what a restore keeps connected, restore refused during a sign-in ([foundation audit](../audit/2026-12-06-foundation-audit.md))
- **Amended:** 2026-12-11, restore asks before it loses a connection made after the backup, and a lost connection stays live at Plaid until the owner removes it (decision 4; #151)
- **Amended:** 2026-12-22, only a restore over a database with no record of a key's removal, such as on a new machine, brings the key back (Consequences; #314)

## Context

To read bank data through Plaid the engine holds two kinds of secret: the owner's two Plaid keys (a client id and a secret), and one access token for each connected bank.

Plaid's documentation, checked on 2026-12-01, states the following. An access token does not expire. It cannot be used on its own: every request also needs the client id and the secret. On the Trial plan an owner can create 10 Items, removing an Item does not allow another to be created, and owners are told to persist their access tokens and not lose track of them. The Trial plan includes products beyond transactions, such as Auth and Identity, so the keys and a token together expose more than the transaction history.

The engine is self-hosted by one owner and runs on the owner's own machine. Setup has to be simple enough that the owner cannot get it wrong, and a restore must not cost a bank connection.

## Decision

1. **The owner enters the Plaid keys through a guided prompt.** The prompt appears the first time a bank is connected. The engine checks the keys with Plaid at once and reports the result.
2. **The engine stores the keys itself, in a file it owns outside the database.** The keys are never placed in the repository, an environment variable, or the database. An owner who prefers to can place the same file by hand.
3. **Replacing the keys uses the same prompt.** The engine tests the new keys first and replaces the old ones only if the new ones work.
4. **Access tokens are stored in the database.** Every backup carries them. A restore keeps a bank connected only if the connection existed when the backup was made and still exists at the provider. A connection made after the backup is lost with its Trial slot, and, unless it was already removed, the restore command says so before it runs and asks the owner to confirm, or refuses with no terminal unless given `--yes` ([ADR-0017](0017-data-folder-backups-and-upgrades.md) decision 15). The restored database no longer holds that connection's token, so the engine can no longer remove its Item at Plaid, and the Item stays live and may keep being billed. The restore never removes the Item itself: the owner runs `bagang bank remove <id>` before the restore to end it, or restores the backup made before the restore, which still holds the token, to bring it back. That file is kept only until 3 newer backups made by restores replace it; once it is gone, the engine can neither bring the connection back nor remove its Item at Plaid.
5. **Tokens are not encrypted separately.** The encryption key would have to sit beside the Plaid keys. Whoever holds those can already use a token, and whoever lacks them cannot.
6. **Secrets are never shown.** No operation, log entry, error message, or journal entry contains a Plaid key, a token, or an agent key. An agent key is shown once, when it is created ([ADR-0005](0005-agent-keys.md)). No log line holds a key, a token, bank text, or a category name written by an agent, and a transaction is named in the log by its identifier ([ADR-0003](0003-change-journal-and-undo.md)).
7. **Only the engine's own account can read its files.** The key file and the database are readable by that account alone. In version 1 that account is the owner's. The engine checks this at every start ([ADR-0017](0017-data-folder-backups-and-upgrades.md)).
8. **A backup is one plain file, made safely.** The method is in [ADR-0017](0017-data-folder-backups-and-upgrades.md) decision 13. The engine does not encrypt the file and asks for no passphrase. The backup command states that the file holds the owner's full transaction history and belongs in encrypted storage.
9. **The engine backs itself up every day.** It makes one snapshot a day without being asked and keeps the last 14. The oldest is removed only after a new backup has passed its check. The backups folder sits inside the data folder by default and is a setting in `settings.json` ([ADR-0017](0017-data-folder-backups-and-upgrades.md)). When that folder cannot be reached, the daily backup fails and the owner's `bagang status` command reports it. The manual command remains. The accounts and sync status operation reports the time of the last backup and whether it failed.
10. **Restore is an owner command carried out by the server.** The tokens travel in the backup, so every connection that existed when the backup was made, and still exists at the provider, stays connected. At the next sync a connection the provider no longer knows is marked removed and reported. Restore is refused while a bank sign-in is waiting for its result. The procedure is in [ADR-0017](0017-data-folder-backups-and-upgrades.md) decision 15.
11. **The Plaid environment is stored with the keys.** The key file records whether the keys are Sandbox keys or real ones. One data folder holds one environment, so Sandbox data lives in a data folder of its own.

## Alternatives considered

- **Environment variables.** Familiar to people who self-host, but Docker's documentation warns that they are available to all processes and can be printed in logs.
- **A secrets file the owner creates and mounts by hand.** The same protection with more steps, and a mistake is found only when the first sync fails.
- **Keys in the database.** One file would restore everything, but a leaked backup would then hold all that is needed to call Plaid.
- **Giving the keys to an agent in conversation.** The keys would pass through the model provider.
- **Tokens outside the database.** A second item to back up, and losing it would lose bank connections that cannot be recreated on the Trial plan.
- **Encrypting tokens inside the database.** No added protection, for the reason given in decision 5. OWASP notes the limited value of encryption when the key cannot be stored separately from the data.
- **Backups encrypted with a passphrase or key.** A lost passphrase or key would lose the history and every bank connection. Home Assistant encrypts backups by default, and since its 2025.2 release allows encryption to be turned off for local storage while its cloud copies stay encrypted. The engine writes backups only to a local folder, so encryption is left to the storage that holds them. If the engine ever uploads backups elsewhere itself, encrypting them becomes a requirement.
- **Manual backups only.** A backup that depends on the owner remembering it is likely to be missing when it is needed, and lost tokens cannot be recovered. Immich and Home Assistant both make backups automatically.

## Consequences

- To restore on a new machine, the owner restores the backup and enters the two Plaid keys once. Every bank connected when the backup was made stays connected, as long as the connection still exists at the provider. A connection made after the backup is lost with its Trial slot.
- A leaked backup exposes the transaction history but cannot be used to call Plaid.
- If the owner copies the engine's whole data folder instead of using the backup command, the copy holds both the keys and the tokens.
- A backup of the whole machine made by the operating system copies the Plaid keys together with the tokens.
- A program running under the engine's account can read both files. The engine does not defend against that, as recorded in [ADR-0005](0005-agent-keys.md).
- Automatic backups sit on the same disk as the database unless the owner points the backups folder at another disk. Otherwise a disk failure loses both.
- A finished backup file may be stored in a synced folder ([ADR-0017](0017-data-folder-backups-and-upgrades.md)). The provider of that folder then holds the full transaction history and the bank tokens, unencrypted.
- A backup restored on a new machine brings back every agent key that was removed after the backup was made, because the database it replaces holds no record of the removal ([ADR-0017](0017-data-folder-backups-and-upgrades.md) decision 15). The owner removes those keys again from the list the server shows. A key made after the backup no longer works after any restore.
- Sandbox data and real data never share a database.
