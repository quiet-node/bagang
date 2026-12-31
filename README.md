# Bagang

A budgeting engine built for AI agents: safe, private, and light.

Bagang is self-hosted and licensed under AGPL-3.0. Each owner runs their own engine and database on their own machine. Agents sort bank transactions into categories through a command-line tool or MCP, every change an agent makes is recorded, its sorting and its corrections can be undone, and each agent holds its own key with its own limits. The engine enforces those limits for agents that cannot run programs under the owner's account; an agent that can run programs under the owner's account has the owner's power, and no key limits it.

The name comes from the three-span bag in the Vietnamese folk tale of the starfruit tree: a limit set before the gold is touched.

## Status

Bagang is in early development. **With `v0.0.5`, you can connect one real bank,** after you practiced with Plaid's Sandbox. Releases below 1.0.0 are pre-releases ([ADR-0022](docs/decisions/0022-release-pipeline.md)).

Plaid is the service that reads your bank for Bagang, and the Sandbox is its practice bank. On Plaid's Trial plan, each real connection uses one of ten that are never given back, and the plan is open only to new Plaid teams in the US and Canada. Accounts and purchases come only from Plaid: importing a file from your bank is switched off.

**Two limits hold for a real bank with `v0.0.5`:**

- **Connect one bank, once, with every account you want counted.** You choose the accounts when you sign in. The purchases of an account you leave out, or open later, are missing from the totals. The same can happen when the bank replaces an account or a card with a new one. When the bank sends such purchases, `bagang sync-status --owner` counts them under `refused`, with the reason `unknown_account`. `v0.0.5` cannot add them afterwards. From `v0.0.5` on, an account that you connected and that the bank's lists have left out for more than 24 hours gets a `not_listed_warning`, unless its connection has a `not_updating_warning`.
- **Do not remove that bank and connect it again.** Totals can then be too high or too low. When the bank stops working, [repair](#8-repair-or-remove-a-connection) it and leave every account ticked: that is safe.

The reason for both: Bagang cannot yet decide in every case which of your accounts a bank's account is ([#375](https://github.com/quiet-node/bagang/issues/375)). From `v0.0.4` on, `bagang bank accounts` [shows that decision and corrects a wrong one](#8-repair-or-remove-a-connection). The two limits stay all the same.

`v0.0.2` and older cannot connect any bank. `bagang status` shows your version: if it is older than `v0.0.5`, [upgrade](#upgrade) first.

## Install

You need one of these:

- a Mac with Apple Silicon: the Apple menu, About This Mac, shows a chip named Apple M1 or later;
- Linux on x86_64 or arm64, which `uname -m` shows as `x86_64` or `aarch64`, with systemd and glibc 2.34 or later. The first line of `ldd --version` shows your glibc version.

Open a terminal under your own account. On a Mac, press Cmd+Space, type `Terminal`, and press Enter. Paste this line, without `sudo`, and press Enter:

```bash
curl -fsSL https://raw.githubusercontent.com/quiet-node/bagang/main/install.sh | sh
```

You see lines like these:

```text
bagang install: downloading bagang-v0.0.5-aarch64-apple-darwin
bagang install: installed v0.0.5 as /Users/you/.local/bin/bagang
bagang install: the server is started and starts again at each login.
bagang install: check it with: bagang status
```

If they say that the server was already running, run the command they show, then go on. If they say neither, stop here: the steps below need the server.

The script checks the download against its `.sha256` file, puts the program in `~/.local/bin/bagang`, and starts the server: the part of Bagang that keeps running in the background. Some messages call it the engine.

**If you also see `add ... to PATH to run bagang by name`,** your terminal cannot find the program yet. Run this once, then open a new terminal window. It prints nothing. On macOS:

```bash
echo 'export PATH="$HOME/.local/bin:$PATH"' >> ~/.zshrc
```

On Linux with Bash, use `~/.bashrc` in place of `~/.zshrc`.

**On Linux, the server stops when you log out.** To keep it running, run this once:

```bash
loginctl enable-linger "$USER"
```

To take Bagang off again, see [Remove](#remove).

## From install to a connected bank

Eight steps, all with Plaid's practice bank. They need `v0.0.5` or later.

Type each command in a terminal, under your own account. Each step says what you see when it worked. When you see something else, read it: it says what is wrong, in plain words or in a line with `"ok":false`, a `message`, and often a `hint` that says what to do. The examples below are made up. Longer explanations are in the [owner's guide](docs/owner-guide.md).

### 1. Check the server

[Install](#install) Bagang, then run:

```bash
bagang status
```

You see the version, and the time of the last backup:

```json
{"ok":true,"data":{"version":"0.0.5","database_newer":null,"backups":{"last_backup_at":"2026-12-24T10:53:15.742Z","last_failure":null,"before_upgrade":null}}}
```

`null` means that there is nothing to report. Bagang shows every time in UTC, which the `Z` at the end means.

If you see `command not found`, run the `echo` line under [Install](#install) and open a new window. If you see `cannot reach the engine`, the server is not running: see [Start, stop and restart the server](docs/owner-guide.md#start-stop-and-restart-the-server).

### 2. Start a practice server

Plaid's **Sandbox** is a practice bank: made-up accounts, free, and no real bank is reached. Plaid's **Production** reaches your real bank. One data folder can hold only one of the two, so practice gets a folder and a server of its own.

1. Make the practice folder. The second server needs its own port, the number programs reach it by:

   ```bash
   mkdir -m 700 ~/bagang-sandbox && echo '{"port": 12508}' > ~/bagang-sandbox/settings.json
   ```

   It prints nothing. If it answers `File exists`, you made the folder before. Then check that `cat ~/bagang-sandbox/settings.json` shows the port 12508, and go on.
2. Start the practice server, and leave this window open:

   ```bash
   BAGANG_DATA_DIR=~/bagang-sandbox bagang serve
   ```

   You see a line that starts with `listening on 127.0.0.1:12508`. The window stays busy, which is right. The server stops when you close the window or press Ctrl+C. To start it again later, run the same command. If it says that port 12508 is taken, the practice server probably runs in another window already: use that one, and do not change the port.
3. Open a **second** window and point it at the practice server:

   ```bash
   export BAGANG_DATA_DIR=~/bagang-sandbox
   echo "$BAGANG_DATA_DIR"
   bagang status
   ```

   The second line shows a path that ends in `bagang-sandbox`, and the third the same kind of answer as in step 1. When the path is empty, this window talks to the installed server: run the `export` line again.

**Run every command of steps 3 to 8 in this second window.** In any new window, run the `export` line first.

### 3. Store the Plaid keys

If you have no Plaid account, create one at [dashboard.plaid.com](https://dashboard.plaid.com). Open its [Keys page](https://dashboard.plaid.com/developers/keys): copy the `client_id` and the secret for **Sandbox**, never the one for Production. Then run:

```bash
bagang bank keys
```

You are asked three things. Answer `sandbox` to the first:

```text
Environment, sandbox or production: sandbox
client_id:
secret:
```

What you type or paste for `client_id` and `secret` is not shown: press Enter after each. The engine tries the keys at Plaid before it keeps them. When they work, you see `"environment":"sandbox"` and `"ok":true`. When you see `plaid_keys_refused`, copy both keys again.

**Type these keys only here.** Never put them in a chat, in a file, or in an agent's settings.

### 4. Connect a bank

```bash
bagang bank connect
```

You see an address and the time it ends:

```text
Open this address in a browser, on any device, and sign in to your bank:
https://...
It is valid until 2026-12-24T22:00:00Z. This command waits for the result. If it is closed, run bagang bank connect again to resume; bagang bank cancel 1 cancels the sign-in.
```

1. Open the address in a browser and leave the command running.
2. Choose a bank, for example First Platypus Bank, and sign in with Plaid's test login: user name `user_good`, password `pass_good`. If a code is asked, it is `1234`. If Plaid's page first asks for a phone number, its test number is `415-555-0010` with the code `123456` ([Plaid's test logins](https://plaid.com/docs/sandbox/test-credentials/)).
3. Finish on Plaid's page, then go back to the terminal. Within seconds you see a line with `"state":"finished"` and `"connection":1`. The bank is connected. If you see another `state`, read [When a sign-in does not finish](docs/owner-guide.md#when-a-sign-in-does-not-finish).

Bagang may ask you whether an account is one you closed before. It asks only when the bank and the last four digits are the same as those of a closed account. Answer `y` when it is the same account, and `n` when it is not. When it lists several, answer with the number of the right one, or `n`. After your answer, the line shows `"connection":1` and `"ok":true`, with no `state`.

If the command ended, failed, or you closed the window, see [When a sign-in does not finish](docs/owner-guide.md#when-a-sign-in-does-not-finish) before you connect again.

### 5. Watch the first sync

List your accounts:

```bash
bagang account list
```

You see each account with `"closed":false`:

```json
{"ok":true,"data":{"accounts":[{"id":1,"name":"Plaid Checking","institution":"First Platypus Bank","last_four":"0000","closed":false}],"cursor":null,"total":1}}
```

The engine reads a new bank within about a minute. See how that went:

```bash
bagang sync-status --owner
```

You see one long line. For each account it holds a part like this one:

```json
"connection":{"id":1,"last_ok_at":"2026-12-24T11:05:09.120Z","error":null,"initial_import_running":false,"needs_repair":false,"provider_reached_at":"2026-12-24T09:41:37Z","not_updating_warning":null,"consent_expires_at":null,"consent_warning":null,"removed_at":null}
```

| Field | What it means |
|---|---|
| `id` | The number of the connection. Step 8 needs it. It is not the account's own `id`. |
| `last_ok_at` | When the bank was last read. `null` means not yet. |
| `initial_import_running` | `true` while older purchases are still coming in. Totals can be too low or too high until it is `false`. |
| `error` | Why the last read failed or that the bank wants you to sign in again, or `null`. The engine tries again by itself after 15 minutes, or after 4 hours while `needs_repair` is `true`. |
| `needs_repair` | `true` means the bank wants you to sign in again: see step 8. |
| `provider_reached_at` | When Plaid last reached the bank, whether or not there was anything new. `null` means Plaid has not said, so it is not known. |
| `not_updating_warning` | Why the data can be old, or `null`: no Plaid keys are stored, the bank needs a new sign-in, no read has worked in the last 24 hours, or Plaid itself has not reached the bank in the last 48 hours. Totals can then be too low, or, while older purchases are still coming in, too low or too high. |
| `not_listed_warning` | From `v0.0.5` on, and beside the account's own `id`, not in `connection`: a warning that the bank's lists have left this account out for more than 24 hours, or `null`. Its new purchases and refunds can be missing, and totals can be too low or too high. While the connection has a `not_updating_warning`, it is `null`, because the list itself can then be old. See [What sync-status shows](docs/owner-guide.md#what-sync-status-shows). |

After the first import, the engine reads the bank about every 4 hours. The other fields are in [What sync-status shows](docs/owner-guide.md#what-sync-status-shows).

### 6. Create an agent key and see your purchases

Purchases are shown only to an agent key: a password that says what one agent may do.

```bash
bagang key create my-agent --kind read-only
```

You see the key once, after `"key":`. It starts with `bagang_readonly_`. Bagang cannot show it again, so leave this window open until your agent has it. Do not save it in a note. If you lose it, remove it and create one with a new name. The three kinds are:

| Kind | What it may do |
|---|---|
| `read-only` | See everything an agent can see, and change nothing. |
| `sorter` | See the purchases that wait for a category, the list of categories, and the sorting rules, which hold names of shops from purchases already sorted. Sort the waiting purchases into spending and income categories, and make rules that also sort later purchases of a shop. |
| `full` | See the same as `read-only`. Sort, correct, undo the changes of agents, and ask you for changes to the categories. |

Pick the smallest kind that does the job. An agent finds its key in the variable `BAGANG_API_KEY`. To look at your purchases yourself, set that variable in this window only. Run this line alone. The window then waits. Now select the key higher up in the window, without the quotes, copy it, paste it, and press Enter. It is not shown:

```bash
read -rs BAGANG_API_KEY
```

Then run:

```bash
export BAGANG_API_KEY
bagang find
```

You see your newest purchases, at most 50, each with its date, its `amount` in cents and the bank's own text. `1250` is 12.50 that left the account, and a minus sign is money that came in. For the totals of a month:

```bash
bagang overview --from 2026-12-01 --to 2026-12-31
```

These totals can be too low or too high while `still_loading` names a bank, `not_updating` names an account, or `refused` counts bank transactions that Bagang refused, and too low while `not_updating` names a bank. The `warning` there says why. Purchases that are not in US dollars are in no total: `refused` counts them with the reason `not_usd` when they were posted in the period or their date is not known. When a purchase was taken in as US dollars and the bank changes its currency later, its earlier amount is still counted, and `refused` counts it in the period of that amount too.

To set up your agent, see [For agents](#for-agents). `bagang key list` lists the keys without showing them, and `bagang key remove 1` stops the key with the `id` 1. A restore on a new machine can make a removed key work again: see [Restore a backup](docs/owner-guide.md#restore-a-backup).

### 7. Set up backups

The engine makes a backup when it first starts and then every day while it runs. It keeps the newest 14, and the ones you make yourself count. Make one now. In the practice window, this backs up the practice data only: the backups of your real data are [P3](#p3-set-up-the-backups).

```bash
bagang backup
```

You see where it is, after `"file":`. **A backup holds all your transactions and your bank tokens:** keep every copy on an encrypted disk. An agent that can run programs under your account can read it there. It does not hold your Plaid keys.

**A backup on the same disk is lost with that disk.** To put them on another one, follow [Backups on another disk](docs/owner-guide.md#backups-on-another-disk). In short, `settings.json` in the data folder names the folder, and the server is restarted.

**To go back to a backup,** run this with the full path that `bagang backup` printed, and keep the quotes:

```bash
bagang restore "/full/path/of/the/backup.db"
```

**It starts at once, and every change made after that backup is lost.** Bagang first makes a backup of the database as it is, and names it in the answer. It asks first only when you would lose a bank connection. Read [Restore a backup](docs/owner-guide.md#restore-a-backup) before you use it on real data.

### 8. Repair or remove a connection

**When `sync-status --owner` shows `"needs_repair":true`, or its `error` or `consent_warning` tells you to,** sign in again. Use the `id` under `connection`, here 1:

```bash
bagang bank repair 1
```

You see an address, as in step 4. Open it and sign in. For a real bank, leave every account ticked. When it worked, you see `"state":"finished"`. Then, for a real bank, compare each account's new purchases with your bank's app, because `bagang account list` does not change when the bank stops sharing an account. The connection is kept, so no new one is used. If it did not finish, see [When a sign-in does not finish](docs/owner-guide.md#when-a-sign-in-does-not-finish).

**To stop reading a bank for good.** This cannot be undone. Do not use it to connect a real bank again: see [Status](#status). Check first that `echo "$BAGANG_DATA_DIR"` still shows the practice folder: in any other window, this names your real bank. Skip it if you only try the steps:

```bash
bagang bank remove 1
```

It shows the bank that ends and how many of its accounts close, then asks. Read the name of the bank first. Only `yes` removes it: any other answer, or Enter alone, removes nothing. In a script, where nobody can answer, add `--yes`.

After a `yes` you see `"removed":true`. Its accounts close. Posted purchases and their categories stay counted, and pending ones no longer count. On the Trial plan, the connection is not given back.

**To see which stored account each of the bank's accounts belongs to, or to correct a wrong one:**

```bash
bagang bank accounts 1
```

Answer by number, or press Enter to change nothing. To take a correction back, run it again and choose the earlier account. `v0.0.3` and older do not have this command.

### Sleep, restart and logs

- **Start.** The installed server starts when you log in, not when the machine starts. On Linux, the `loginctl` command in [Install](#install) makes it start with the machine. After a failure it starts again by itself. On Linux it stops at your last logout, unless you ran that command.
- **Sleep.** Bagang never wakes the machine and never keeps it awake. A backup or a bank read that was due while the machine slept runs once, within about a minute after it wakes.
- **Logs.** The `logs` folder in the data folder has one file for each day the server wrote something, and keeps at least the newest 14 files. If the server does not start at all, read `~/Library/Logs/bagang.log` on macOS, or run `journalctl --user -u bagang.service` on Linux.

More is in the owner's guide: [Folders and files](docs/owner-guide.md#folders-and-files), and [Start, stop and restart the server](docs/owner-guide.md#start-stop-and-restart-the-server).

## Production: your first real bank

Do this only with `v0.0.5` or later, and after the eight steps above worked for you in the Sandbox. These steps were compared with Plaid's pages on 2026-12-24. Plaid changes its pages, so read them again if you see something else.

Know this first:

- **One bank only, and never removed and connected again.** [Status](#status) says why, and what to do instead.
- **Ten connections, for good.** Plaid's Trial plan gives 10 real connections, and removing one does not give it back ([billing](https://plaid.com/docs/account/billing/)). One sign-in at one bank is one connection.
- **The installed server only.** Real data goes in the installed release and its own data folder, never in the practice folder ([ADR-0017](docs/decisions/0017-data-folder-backups-and-upgrades.md)).

### P1. Start the Plaid Trial

The Trial is open only to new Plaid teams in the US and Canada, created on or after 2026-04-15 ([billing](https://plaid.com/docs/account/billing/)). Sign in at Plaid, confirm your email address, and fill in the form at [dashboard.plaid.com/trial-plan](https://dashboard.plaid.com/trial-plan). Plaid says that approval usually takes under a minute. Your Production secret is then on the [Keys page](https://dashboard.plaid.com/developers/keys).

Plaid also has a command-line tool of its own. Do not connect your bank with its `plaid link`: that uses one of the ten, and Bagang cannot use the connection. Plaid asks for a company and application profile only when you move to a paid plan.

### P2. Point your terminal at the installed server

Open a new window and run:

```bash
unset BAGANG_DATA_DIR
bagang status
```

You see the version, as in step 1. If the server cannot be reached, [start the installed one](docs/owner-guide.md#start-stop-and-restart-the-server). Do not use `bagang serve` here: that server stops when you close the window.

**Run P3 to P5 in this window,** never in the practice window.

### P3. Set up the backups

Put them on another, encrypted disk ([how](docs/owner-guide.md#backups-on-another-disk)), then run `bagang backup` and check that `"file":` names that disk.

### P4. Store the Production keys

Run `bagang bank keys` as in step 3, and answer `production`. Give the same `client_id` and the **Production** secret. If it answers `plaid_environment_mismatch`, a practice bank was connected in this data folder, or a practice sign-in was started there not long ago. One data folder holds the banks of one environment only. If you only started a sign-in, try again the next day.

### P5. Connect the bank

Before your first real sign-in, open [Link customization](https://dashboard.plaid.com/link/data-transparency-v5) in Plaid's Dashboard. Under **Data Transparency Messaging**, choose at least one use case, then publish the change. Plaid says that new customers in the US and Canada must do this to connect a real bank ([Plaid's page about it](https://plaid.com/docs/link/customization/)).

Before you sign in, Plaid shows a page on which you agree to share your data. The reason named there comes from that use case setting in your own Plaid Dashboard. The page also lists contact details, because Plaid makes them [part of what it asks for with transactions](https://plaid.com/docs/link/data-transparency-messaging-migration-guide/); Bagang never requests them from Plaid.

Then run `bagang bank connect` as in step 4, and sign in with your real bank login on the page it opens. **Tick every account you want counted:** `v0.0.5` cannot add one later. Some banks, for example Chase, send you to their own website to sign in. Bagang has been tried with Plaid's practice bank of that kind, not with a real one. Then look at the first sync, as in step 5.

- **If it fails,** read [When a sign-in does not finish](docs/owner-guide.md#when-a-sign-in-does-not-finish) before you try again. A second try can use one more of the ten. Plaid shows how many you have used on its [Dashboard homepage](https://dashboard.plaid.com/overview).
- **Never connect the same bank twice.** A second sign-in can break the first connection. Bagang refuses it when Plaid says that it is the same bank.
- **If you forgot an account,** leave it out: its purchases are not counted. Do not remove the bank to add it: see [Status](#status).

Then create the agent key for real data in this window, as in step 6. A key of the practice server does not work here. Read "What a key cannot do" under [For agents](#for-agents) first: an agent with a terminal under your account can do all that you can, whatever its key says.

## Upgrade or remove Bagang

### Upgrade

In a new window, where you did not run the `export` line for the practice server, run the [install](#install) command again. For a given version, end it with `| sh -s -- v0.0.5` instead of `| sh`. Do not go back to an older version: once a newer one has upgraded the database, an older one only shows the status and restores a backup. It replaces the program, but a server that is running keeps the old one, so the script prints the command that restarts it. Run that command: until then, the other `bagang` commands answer `version_mismatch`. Stop a practice server with Ctrl+C and start it again too.

### Remove

This uninstalls the program and its server. Stop a practice server with Ctrl+C first. Your banks stay connected at Plaid: to end a connection for good, [remove it](#8-repair-or-remove-a-connection) before you uninstall, but not when you only move to a new machine. On macOS:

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

This keeps your data folder and the practice folder `~/bagang-sandbox`, with the database, its backups, your Plaid keys and your bank tokens ([ADR-0017](docs/decisions/0017-data-folder-backups-and-upgrades.md)). Where it is: [Folders and files](docs/owner-guide.md#folders-and-files).

## For agents

**Connect through MCP,** the standard way for an agent to use a tool. The address is `http://127.0.0.1:12507/mcp`, or port 12508 for the practice server. The agent sends its key in the header `Authorization: Bearer <key>`. For Claude Code, save this as the file `.mcp.json` in the folder where you start it. While you practice, write 12508 in place of 12507:

```json
{"mcpServers": {"bagang": {"type": "http", "url": "http://127.0.0.1:12507/mcp", "headers": {"Authorization": "Bearer ${BAGANG_API_KEY}"}}}}
```

**Give the agent its key** as the variable `BAGANG_API_KEY` in that agent's own settings. Do not write the key itself in the file above, and do not put it in your shell profile, which every program you start from a terminal reads. An agent you start from the window of step 6 has that window's key. The first time you start Claude Code in that folder it asks whether to use the server in the file: say yes. `/mcp` then shows whether `bagang` is connected. Another agent has its own place for the address and the header: see its documentation.

**Start Claude Code with nothing but Bagang** when it only has to sort. The `read-only` key of step 6 cannot sort, so make one that can:

```bash
bagang key create my-sorter --kind sorter
```

Put it into this window as in step 6, with `read -rs BAGANG_API_KEY` and then `export BAGANG_API_KEY`. Then run this in the folder with the file above:

```bash
CLAUDE_CODE_DISABLE_ARTIFACT=1 claude -p "Sort my 10 oldest purchases that have no category in Bagang. Make no rules. Show me a table, and the batch number." \
  --setting-sources project,local --strict-mcp-config --mcp-config .mcp.json --tools "" --allowedTools "mcp__bagang"
```

- `--tools ""` takes away its own tools: the terminal, files and the web.
- `--strict-mcp-config` leaves out every other server you have set up and the services connected to your Claude account. Without it they come along, and through them the agent could send your purchases somewhere else.
- `CLAUDE_CODE_DISABLE_ARTIFACT=1` keeps out a server that `--strict-mcp-config` can still load: Claude's own, which publishes pages. You need both.

Tried with Claude Code 2.1.358 on Linux on 2026-12-27: it had the ten Bagang tools and no other. Its options can change ([list](https://code.claude.com/docs/en/cli-reference)), so ask it for the names of its tools before the first sorting. A `sorter` key cannot undo: to take a sorting back, use a `full` key. The purchases the agent reads still go to the company that runs the model, and that is up to 50 at a time, even when it sorts only 10.

**A new category waits for a yes.** An agent with a `full` key can ask for one, or for a change to one. `bagang request list` shows the requests, and `bagang request approve 1` or `bagang request decline 1` answers the waiting one with the `id` 1. Where the agent's program can show a question, Bagang asks there instead, and an accept applies the change at once. **Bagang cannot tell whether you or the program gave that answer** ([ADR-0009](docs/decisions/0009-owner-approval-for-category-changes.md)), so look through the list from time to time: such a request has `client` after `"answered_by":`. The list shows 50 requests at a time, the oldest first. If the answer has a number after `"cursor":`, run the command again with `--cursor` and that number to see the next ones.

**Or use the command-line tool.** The Agent Skill that teaches an agent the `bagang` command is the folder [`skills/bagang`](skills/bagang/SKILL.md). Copy it, or link it, into the skills folder of your agent. This way is for you and for agents you supervise.

**What a key cannot do.** Read this before you let an agent work alone:

- A key limits only an agent that cannot run programs under your account. An agent with a terminal there, or with tools that read and write your files, has your power, whatever its key says.
- So connect an agent that works alone, or that reads bank text, through MCP, and give it no terminal and no file tools under your account.
- Bagang cannot stop an agent from sending out what it was allowed to read. An agent that reads bank text should have no way to send messages or reach the web ([ADR-0008](docs/decisions/0008-untrusted-bank-text.md)).
- The Skill tells an agent never to send transaction data anywhere and never to open a link found in bank text. That is an instruction, not a lock.

### Clients tested

No client is listed as supported yet. Every client below, as tested, has the owner's power, so no key limits it. The full results are in section 5 of the [product requirements](docs/prd/product-requirements.md).

| Client | MCP at the `settings.json` port with its key | A sandboxed command reaches `127.0.0.1` at that port when |
|---|---|---|
| Claude Code | Yes, directly, on macOS and Linux. On macOS, the sandbox does not affect it. | macOS: `sandbox.network.allowLocalBinding` is `true`, which opens every localhost port to sandboxed commands. Linux: not tested; the documented route is `sandbox.excludedCommands`, which removes the sandbox's limits for that command. |
| OpenAI Codex CLI | Yes, directly. Tool calls need `default_tools_approval_mode = "approve"` in `codex exec`. | macOS: `--sandbox workspace-write` with `sandbox_workspace_write.network_access` set to `true`, which turns on network access for its commands in general. Linux: not tested. |
| Claude desktop app (Chat) | Yes, through a local helper program, `mcp-remote`. | Not tested: its commands run in a virtual machine, not on your machine. |

Use the address `127.0.0.1`, never `localhost`: the engine refuses `localhost`. The port is 12507 unless `settings.json` in the data folder names another.

## Documents

- [Owner's guide](docs/owner-guide.md): folders, restart, backups on another disk, restore, a new machine, and what to do when a sign-in does not finish.
- [Product requirements](docs/prd/product-requirements.md): vision, scope, success metrics, operations, architecture, and roadmap.
- [Decision records](docs/decisions/): one record for each design decision, with the facts checked, the alternatives, and the open items.

## Contributing

Outside contributions are not accepted yet. See [CONTRIBUTING.md](CONTRIBUTING.md).

## License

[AGPL-3.0](LICENSE).
