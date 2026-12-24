# Bagang

A budgeting engine built for AI agents: safe, private, and light.

Bagang is self-hosted and licensed under AGPL-3.0. Each owner runs their own engine and database on their own machine. Agents sort bank transactions into categories through a command-line tool or MCP, every change an agent makes is recorded and can be undone, and each agent holds its own key with its own limits. The engine enforces those limits for agents that cannot run programs under the owner's account; an agent that can run programs under the owner's account has the owner's power, and no key limits it.

The name comes from the three-span bag in the Vietnamese folk tale of the starfruit tree: a limit set before the gold is touched.

## Status

Bagang is in early development. The engine is partly built: it installs and runs, bank sync is being tested against Plaid's Sandbox, and it is not ready for a real bank yet. Early releases, below 1.0.0, are published as pre-releases to test installing and upgrading ([ADR-0022](docs/decisions/0022-release-pipeline.md)).

**Connect only Plaid's Sandbox for now.** A real connection on Plaid's Trial plan uses one of ten that are never given back, so do not connect a real bank account yet. Two things must happen first, in this order: the owner's trial of connect, sync, repair and remove in Plaid's Sandbox ([#31](https://github.com/quiet-node/bagang/issues/31), [#32](https://github.com/quiet-node/bagang/issues/32)), then a release that holds the bank features ([#195](https://github.com/quiet-node/bagang/issues/195)). After that, follow [Production](#production-your-first-real-bank).

The design is in the documents below, and progress is tracked in the repository's issues.

## Install

Bagang runs on Apple Silicon Macs and on Linux (x86_64 and arm64, glibc 2.34 or later, with systemd). Install it under your own account, with no `sudo`:

```bash
curl -fsSL https://raw.githubusercontent.com/quiet-node/bagang/main/install.sh | sh
```

The script installs the newest release as `~/.local/bin/bagang`, after checking the download against its `.sha256` file, and starts the server as a launch agent on macOS or a systemd user unit on Linux. To install a given version, end the command with `| sh -s -- v0.0.2` instead of `| sh`.

If the script says to add `~/.local/bin` to your PATH (the list of folders your terminal searches for programs), the command `bagang` is not found until you do. On macOS, run this once, then open a new terminal:

```bash
echo 'export PATH="$HOME/.local/bin:$PATH"' >> ~/.zshrc
```

Check the server with `bagang status`.

On Linux, the server stops at your last logout unless lingering is on:

```bash
loginctl enable-linger "$USER"
```

### Upgrade

Run the install command again. It replaces the program and leaves the running server alone, then prints the command that restarts it. Until the restart, every command is refused with a version error.

### Remove

On macOS:

```bash
launchctl bootout "gui/$(id -u)/com.github.quiet-node.bagang"
rm ~/Library/LaunchAgents/com.github.quiet-node.bagang.plist ~/.local/bin/bagang
```

On Linux:

```bash
systemctl --user disable --now bagang.service
rm ~/.config/systemd/user/bagang.service ~/.local/bin/bagang
systemctl --user daemon-reload
```

This leaves the data folder in place, with the database, its backups, your Plaid keys and your bank tokens ([ADR-0017](docs/decisions/0017-data-folder-backups-and-upgrades.md)).

## From install to a connected bank

Run every command below in a terminal, under your own account. Each step gives its commands and what they do.

**Steps 3, 5, 6 and 8, and the `bagang sync-status` command in step 7, need a release newer than `v0.0.2`,** which has none of these commands. To check yours, run `bagang bank --help`: if it answers `unrecognized subcommand`, your release is too old, and no bank can be connected with it, not even in the Sandbox.

### 1. Install and check the server

1. Install, as in [Install](#install) above. The server starts at login and starts again after a failure.
2. Check it:

   ```bash
   bagang status
   ```

   It asks the running server for its version and prints it. If it says it cannot reach the engine, the server is not running.

### 2. Try a bank in Plaid's Sandbox first

Plaid has two environments. **Sandbox** is Plaid's practice bank: made-up accounts, free, and no real bank is reached. **Production** reaches your real bank. On Plaid's Trial plan, Production allows 10 connections in total, and a connection is never given back, even when you remove it ([ADR-0013](docs/decisions/0013-bank-client-and-connecting-a-bank.md)). The Sandbox uses none of the ten. One data folder holds one environment, chosen when you store the keys in step 3, so the Sandbox gets a folder and a server of its own beside the real one. Do these two steps first, then steps 3 to 8 below in the same terminal talk to the Sandbox server.

1. Make the folder and name a port other than 12507, which the installed server uses:

   ```bash
   mkdir -p -m 700 ~/bagang-sandbox && echo '{"port": 12508}' > ~/bagang-sandbox/settings.json
   ```

   This makes a folder only your account can open, with a settings file in it. The engine refuses a data folder that another account can open. You should see no output.
2. In one terminal window, start the Sandbox server and leave it running:

   ```bash
   BAGANG_DATA_DIR=~/bagang-sandbox bagang serve
   ```

   In a second window, run `export BAGANG_DATA_DIR=~/bagang-sandbox`, then the commands below. Check that it answers with `bagang status`. Run the `export` line again in every new terminal: without it, the commands talk to the installed server.

### 3. Store the Plaid keys

```bash
bagang bank keys
```

The engine asks for the environment (`sandbox` or `production`), then your Plaid `client_id` and `secret` from the Keys page of the [Plaid dashboard](https://dashboard.plaid.com). If you have no Plaid account, create one there first. Type them only into this prompt: they are not shown as you type, and never paste them into a chat, a file, a settings file or an agent's configuration. The engine checks them with Plaid first and keeps any keys it already holds unless the new ones work. Use `sandbox` and your Sandbox keys here.

### 4. Create an agent key

```bash
bagang key create my-agent --kind read-only
```

This prints the key once. The kinds are `read-only`, `sorter` and `full`: pick the smallest one the agent needs. Set the key as the variable `BAGANG_API_KEY` in that agent's own settings, never as a literal in a config file or in your shell profile. `bagang key list` shows your keys without their values, and `bagang key remove <id>` removes one.

### 5. Connect a bank

```bash
bagang bank connect
```

It prints an address on Plaid's hosted page. Open it in a browser, on any device, and sign in to the bank. In the Sandbox, Plaid shows test bank logins. Use the address only while the sign-in waits, until the time the command prints at the latest. Once the sign-in has ended, do not use its address again: Plaid's page may still open there, but the engine does not keep a sign-in finished on it. The command waits for the result. It asks a question only when a new account may be one you closed before.

If you close the terminal, run `bagang account list` first, because the server can finish the sign-in without it. If the bank's accounts are listed with `"closed": false`, the bank is connected: do not connect it again. An account with `"closed": true` does not count. If none is open, run `bagang bank connect` again. While the first sign-in still waits, the command shows the same address until that expires, and a sign-in that only waits for your answers is shown again after that too. While a sign-in still waits for Plaid's result after its address expired, the command is refused until the server has ended that sign-in, which takes up to six hours while Plaid cannot be reached. A sign-in that ended, as after a failure at Plaid or a cancel, is not shown again: the command starts a new one and shows a new address. Always open the address the command shows now, until the time shown with it at the latest, never an older one. `bagang bank cancel <id>`, with the identifier the command printed, cancels a waiting sign-in at once. A connection cannot be undone.

**A real bank on the Trial plan uses one of ten connections that are never given back, even if you remove it. Repair a connection instead of connecting again.** Until the warning in [Status](#status) is lifted, connect only the Sandbox.

### 6. See accounts and sync status

```bash
bagang account list
```

This lists your accounts, closed ones included. It needs no key. While the engine runs, it reads a newly connected bank at its next check, within about a minute. While the bank is still importing your history, the engine reads it again every 2 minutes. After that it reads the bank about every 4 hours. To see each account's connection state and the last backup, run:

```bash
bagang sync-status --owner
```

It needs no key. Under `connection`, each account shows its last successful sync in `last_ok_at`, which is `null` before the first one, and, while a sync is failing, the reason in `error`. `"needs_repair": true` means the connection needs step 8. `not_updating_warning` says in words when a bank is no longer read, and why: no Plaid keys are stored, the bank needs a new sign-in, or no sync has succeeded in the last 24 hours. The overview gives your agent the same warning beside the totals. For the backups, check `last_failure`. An agent reads the same with `bagang sync-status` and a `read-only` or `full` key.

### 7. Backups

The engine makes a backup every day while it runs and keeps the newest 14, counting the ones you make yourself. Make one now with:

```bash
bagang backup
```

Backups go in a `backups` folder inside the data folder. A backup holds your full transaction history and your bank tokens, so keep copies only in encrypted storage. It does not hold your Plaid keys: after a restore on a new machine, do step 3 again. The answer of the restore says so in `bank_keys_warning`. To put backups on another disk, put `backups_folder` in `settings.json` in the data folder, creating the file if it is not there, then restart the server:

```json
{"backups_folder": "/Volumes/Backup/bagang"}
```

The data folder is `~/Library/Application Support/bagang` on macOS and `~/.local/share/bagang` on Linux. For `backups_folder`, write the full path, without `~`. The folder that holds it (`/Volumes/Backup` here) must exist; the engine makes the last folder. Backups already made are not moved. If the other disk is not connected, the backup fails and is tried again every 15 minutes, and `bagang sync-status --owner` shows the failure in `last_failure`, which stays there after a later backup works: compare it with `last_backup_at`. Keep the `port` line in the file if you set one. To restart the installed server, run `launchctl kickstart -k gui/$(id -u)/com.github.quiet-node.bagang` on macOS or `systemctl --user restart bagang.service` on Linux.

To go back to a backup, run this while the server runs:

```bash
bagang restore "<file>"
```

Write the full path of the backup, without `~`, and keep the quotes: the data folder on macOS has a space in its path. The engine first backs up the current database, and keeps the last 3 of these safety copies. Then it replaces the database, so every change made after the backup is lost. A key that was removed in the database being replaced stays removed. **On a new machine there is no such record, so a key you removed after the backup works again.** After every restore, read `active_keys` in the answer, which lists every key that works, and remove each one you do not want with `bagang key remove <id>`. An agent key created after the backup stops working: create a new one, as in step 4, with a name no key has had, because a used name is refused. It asks before it loses a bank connection made after the backup.

### 8. Repair or remove a connection

- When the bank asks you to sign in again, `bagang sync-status --owner` shows `"needs_repair": true`. Run `bagang bank repair <connection>` with the `id` inside `connection`, not the account's own `id`. It prints an address to open in a browser. The stored connection is kept and no new one is used.
- To stop a connection, run `bagang bank remove <connection>`. It acts at once, with no question. Polling stops and its accounts close. Their posted transactions stay counted, and pending ones do not. A removal cannot be undone, and a real connection's Trial slot is not given back.
- To see which stored account each of the bank's accounts belongs to, or to correct a wrong one, run `bagang bank accounts <connection>` and answer by number. To take a correction back, run it again and choose the earlier account.

### Sleep, restart and logs

- The server starts when you log in. On Linux it stops at your last logout unless lingering is on (see [Install](#install)).
- The engine never keeps the machine awake and never wakes it. About once a minute it checks the clock, so a bank poll or a backup that fell due while the machine slept runs once after it wakes. A daily backup that fails is tried again after 15 minutes. After a bank fails to sync, only that bank is tried again after 15 minutes, unless it waits for you to repair it.
- The log files are in the `logs` folder inside the data folder, one file a day, the last 14 kept. If the installed server does not start, read `~/Library/Logs/bagang.log` on macOS or run `journalctl --user -u bagang.service` on Linux. A failure before the log opens, such as a mistake in `settings.json` or a data folder that another account can open, is not in the `logs` folder. A later one, such as a port already in use, is in both.

## Production: your first real bank

Do this only after the Sandbox steps above work for you, and only once the warning in [Status](#status) is lifted. It is lifted when the owner's trial in Plaid's Sandbox has passed ([#31](https://github.com/quiet-node/bagang/issues/31), [#32](https://github.com/quiet-node/bagang/issues/32)) and a release holds the bank features ([#195](https://github.com/quiet-node/bagang/issues/195)). These steps were checked on 2026-12-21 against [Plaid's Quickstart](https://plaid.com/docs/quickstart/), [billing page](https://plaid.com/docs/account/billing/) and [OAuth page](https://plaid.com/docs/link/oauth/); Plaid changes its pages, so read them again if a step does not match what you see.

**Know this first:**

- The Trial plan gives **10 Production connections** (Plaid calls each one an "Item": one sign-in to one bank). **Removing a connection does not give the slot back.** Connect each bank once, and repair a connection instead of connecting again.
- Real data runs only on the **installed release program** from [Install](#install), in its own default data folder. A development build refuses that folder, so real data never meets unfinished code ([ADR-0017](docs/decisions/0017-data-folder-backups-and-upgrades.md) decision 17).
- Your real keys and your Sandbox keys never share a folder. The installed server uses the default folder, on port 12507. The Sandbox server of step 2 uses `~/bagang-sandbox`.

### P1. Start the Plaid Trial

Plaid has a command-line tool for this ([Quickstart](https://plaid.com/docs/quickstart/)). Install it by the instructions on that page. The Trial is open only to new Plaid teams in the US and Canada, created on or after 2026-04-15 ([billing](https://plaid.com/docs/account/billing/), checked on 2026-12-22). If you have no Plaid account yet, run `plaid register` first. Then run:

```bash
plaid login
plaid trial
```

`plaid login` signs you in to your Plaid account in a browser. `plaid trial` opens the Trial's application form in a browser. Approval usually takes under a minute. The Plaid tool then saves your Production keys on this computer, and they also appear on the Keys page of the Plaid dashboard. Do not connect your bank with `plaid link`: that connection would use one of the ten, and Bagang could not use it.

### P2. Fill in the application profile

In the Plaid dashboard, fill in your application profile with a real description of what you use Plaid for, for example "a personal budgeting tool that I run on my own computer to read my own bank transactions". **Do not leave it empty: some banks refuse an empty profile.**

### P3. Point your terminal at the real server

In a new terminal window, make sure `BAGANG_DATA_DIR` is not set, so the commands talk to the installed server:

```bash
unset BAGANG_DATA_DIR
bagang status
```

You should see the server's version. If it says it cannot reach the engine, start the installed server with `launchctl kickstart gui/$(id -u)/com.github.quiet-node.bagang` on macOS or `systemctl --user start bagang.service` on Linux. The error also names `bagang serve`: do not use it here, because that server stops when you close the terminal.

### P4. Store the Production keys

```bash
bagang bank keys
```

Answer `production`, then type your Production `client_id` and `secret` from the Keys page, as in step 3. They are not shown as you type. Never paste them anywhere else.

### P5. Connect your first bank

An OAuth bank (for example Chase) sends you to its own website to sign in. Plaid states that these sign-ins "will function properly on web even if you don't set up a redirect URI" ([OAuth](https://plaid.com/docs/link/oauth/)), and the hosted page that `bagang bank connect` uses is a web sign-in ([ADR-0013](docs/decisions/0013-bank-client-and-connecting-a-bank.md)), so you do not register one. Connect each bank once: a second sign-in at a connected bank can break the first connection, and Bagang refuses it when Plaid says it is the same bank. To sign in again, run `bagang bank repair <connection>`. Bagang has not yet been tried against an OAuth bank, so that first sign-in is also the test.

A repair offers no choice of accounts until [#328](https://github.com/quiet-node/bagang/issues/328), so it cannot share one more account of a connected bank. To share one today, run `bagang bank remove <connection>`, then `bagang bank connect`, and tick every account to share on the bank's page, the earlier ones too. What this does to your history:

- Posted purchases and their categories stay, and stay counted.
- Pending purchases of the removed connection leave the pending line. The new connection reports those that are still pending.
- The connect command can ask which stored account a reported account continues. With the right answer, a purchase that both connections report is counted once.
- A purchase whose amount or date the bank changed while it was disconnected can count twice, and one the bank withdrew in that time stays counted.
- The removal cannot be undone, and on Plaid's Trial plan the new connection uses one more of the ten that are never given back.

```bash
bagang bank connect
```

Open the address it prints in a browser, sign in to the bank, and answer any question it asks, as in step 5. Then check the result with `bagang account list`. Step 6 shows the sync state, and steps 7 and 8 cover backups and repair.

If a bank refuses or fails, check `bagang account list` first, because a connection that finished uses a slot. If the bank has no account there with `"closed": false`, do what the command says. When it says that the sign-in failed at Plaid, that sign-in has ended: run `bagang bank connect` again and open the new address, never the old one. While the command still waits, the sign-in has not ended: use the address the command printed, until the time printed with it at the latest, or give up with `bagang bank cancel <id>`. Read the log (see [Sleep, restart and logs](#sleep-restart-and-logs)) before you try again.

## For agents

Create each agent's key as in step 4 above. An agent connects through MCP at `http://127.0.0.1:12507/mcp`, with the header `Authorization: Bearer <key>`, the key read from `BAGANG_API_KEY`. The Agent Skill that teaches an agent to use the `bagang` command-line tool is the folder [`skills/bagang`](skills/bagang/SKILL.md). Copy it, or link it, into the skills folder of your agent. Key limits hold only against an agent that cannot run programs under your account. An agent that works unattended, or that reads bank text, is connected through MCP and is given no terminal under your account. The command-line tool is for you and for agents you supervise. Bagang cannot stop an agent from sending out data it was allowed to read, so an agent that reads bank text should also have no way to send messages or reach the web: that is a second setup rule beside the first, and the risk that remains if you ignore it ([ADR-0008](docs/decisions/0008-untrusted-bank-text.md)). The Skill tells an agent never to send transaction data anywhere and never to open a link found in bank text. No agent is listed as supported yet: the owner chooses them from the clients below.

### Clients tested

Every client below, as tested, has the owner's power, so no key limits it. The full results are in section 5 of the [product requirements](docs/prd/product-requirements.md).

| Client | MCP at the `settings.json` port with its key | A sandboxed command reaches `127.0.0.1` at that port when |
|---|---|---|
| Claude Code | Yes, directly. The sandbox does not affect it. | macOS: `sandbox.network.allowLocalBinding` is `true`, which opens every localhost port to sandboxed commands. Linux: not tested; the documented route is `sandbox.excludedCommands`, which removes the sandbox's limits for that command. |
| OpenAI Codex CLI | Yes, directly. Tool calls need `default_tools_approval_mode = "approve"` in `codex exec`. | macOS: `--sandbox workspace-write` with `sandbox_workspace_write.network_access` set to `true`, which turns on network access for its commands in general. Linux: not tested. |
| Claude desktop app (Chat) | Yes, through a local helper program, `mcp-remote`. | Not tested: its commands run in a virtual machine, not on your machine. |

Use the address `127.0.0.1`, never `localhost`: the engine refuses `localhost`. The port is 12507 unless `settings.json` in the data folder names another.

## Documents

- [Product requirements](docs/prd/product-requirements.md): vision, scope, success metrics, operations, architecture, and roadmap.
- [Decision records](docs/decisions/): one record for each design decision, with the facts checked, the alternatives, and the open items.

## Contributing

Outside contributions are not accepted yet. See [CONTRIBUTING.md](CONTRIBUTING.md).

## License

[AGPL-3.0](LICENSE).
