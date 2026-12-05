# ADR-0007: Secret storage for bank access

- **Status:** Accepted
- **Date:** 2026-12-01
- **Amended:** 2026-12-03, version 1 is a plain program that runs under the owner's account ([ADR-0015](0015-packaging-and-running.md))

## Context

To read bank data through Plaid the engine holds two kinds of secret: the owner's two Plaid keys (a client id and a secret), and one access token for each connected bank.

Plaid's documentation, checked on 2026-12-01, states the following. An access token does not expire. It cannot be used on its own: every request also needs the client id and the secret. On the Trial plan an owner can create 10 Items, removing an Item does not allow another to be created, and owners are told to persist their access tokens and not lose track of them. The Trial plan includes products beyond transactions, such as Auth and Identity, so the keys and a token together expose more than the transaction history.

The engine is self-hosted by one owner and runs on the owner's own machine. Setup has to be simple enough that the owner cannot get it wrong, and a restore must not cost a bank connection.

## Decision

1. **The owner enters the Plaid keys through a guided prompt.** The prompt appears the first time a bank is connected. The engine checks the keys with Plaid at once and reports the result.
2. **The engine stores the keys itself, in a file it owns outside the database.** The keys are never placed in the repository, the container image, an environment variable, or the database. An owner who prefers to can place the same file by hand.
3. **Replacing the keys uses the same prompt.** The engine tests the new keys first and replaces the old ones only if the new ones work.
4. **Access tokens are stored in the database.** Every backup carries them, so a restore keeps every bank connected.
5. **Tokens are not encrypted separately.** The encryption key would have to sit beside the Plaid keys. Whoever holds those can already use a token, and whoever lacks them cannot.
6. **Secrets are never shown.** No operation, log entry, error message, or journal entry contains a Plaid key or a token.
7. **Only the engine's own account can read its files.** The key file and the database are readable by that account alone. In version 1 that account is the owner's.
8. **A backup is one plain file, made safely.** The engine makes a consistent snapshot with the database's own copy method, which is correct even while the engine is running. It does not encrypt the file and asks for no passphrase. The backup command states that the file holds the owner's full transaction history and belongs in encrypted storage.
9. **The engine backs itself up every day.** It makes one snapshot a day without being asked, keeps the last 14, and stores them in a backups folder beside the database. The manual command remains. The accounts and sync status operation reports the time of the last backup and whether it failed.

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

- To restore on a new machine, the owner restores the backup and enters the two Plaid keys once. Every bank stays connected.
- A leaked backup exposes the transaction history but cannot be used to call Plaid.
- If the owner copies the engine's whole data folder instead of using the backup command, the copy holds both the keys and the tokens.
- A program running under the engine's account can read both files. The engine does not defend against that, as recorded in [ADR-0005](0005-agent-keys.md).
- Automatic backups sit on the same disk as the database unless the owner points the backups folder at another disk or a synced folder. Otherwise a disk failure loses both.
