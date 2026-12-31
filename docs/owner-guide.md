# Owner's guide

Longer explanations for the person who runs Bagang. The steps from install to a connected bank are in the [README](../README.md#from-install-to-a-connected-bank), which also names [the two limits for a real bank](../README.md#status).

## Folders and files

| What | macOS | Linux |
|---|---|---|
| The program | `~/.local/bin/bagang` | `~/.local/bin/bagang` |
| The data folder | `~/Library/Application Support/bagang` | `~/.local/share/bagang` |
| Startup messages | `~/Library/Logs/bagang.log` | `journalctl --user -u bagang.service` |

The practice server's data folder is `~/bagang-sandbox`. In a data folder you find:

- `bagang.db`: the database, with your transactions, categories and bank tokens. Never edit it, and never put the data folder in a synced folder or on a network drive.
- `plaid-keys.json`: your Plaid keys. Only your account can read it.
- `settings.json`: optional, with the two settings below.
- `backups`: the backups, unless you chose another folder.
- `logs`: one file for each day the server wrote something. At least the newest 14 files are kept. The date in the name is in UTC.

`settings.json` knows two settings. Any other name in it stops the server from starting.

| Setting | Meaning | Without it |
|---|---|---|
| `port` | The port on `127.0.0.1` that agents use. | 12507 |
| `backups_folder` | The full path of the folder for backups. | `backups` in the data folder |

Only your own account may open the data folder. If another account can, the server does not start, and the message says what to change. If it gives a `chmod` command, copy that command as it is, with the quotes around the path.

## Start, stop and restart the server

These are for the installed server. On macOS:

| To | Run |
|---|---|
| start it | `launchctl kickstart gui/$(id -u)/com.github.quiet-node.bagang` |
| restart it | `launchctl kickstart -k gui/$(id -u)/com.github.quiet-node.bagang` |

On Linux:

| To | Run |
|---|---|
| start it | `systemctl --user start bagang.service` |
| restart it | `systemctl --user restart bagang.service` |

Then run `bagang status` in a window where `BAGANG_DATA_DIR` is not set. If it still cannot reach the engine, read the startup messages: on macOS with `cat ~/Library/Logs/bagang.log`, on Linux with `journalctl --user -u bagang.service`. The usual causes are a mistake in `settings.json`, a data folder that another account can open, and a port that another program uses. The message says what to do.

The practice server runs in its own window: press Ctrl+C there to stop it, and run `BAGANG_DATA_DIR=~/bagang-sandbox bagang serve` to start it again.

Run the install command only in a window where `BAGANG_DATA_DIR` is not set. Otherwise the installer looks for the new server in the wrong folder, and can say that it did not answer.

## Backups on another disk

For the installed server, use a window where `BAGANG_DATA_DIR` is not set. For the practice server, use the window where you ran `export`.

1. **Choose the folder.** On macOS, `ls /Volumes` lists your disks by name. Write its full path, without `~`. The folder that holds it must exist, and the engine makes the last one. With `/Volumes/Backup/bagang`, `/Volumes/Backup` is the disk, and `bagang` is made for you.

   On a Linux machine where the disk is mounted at a fixed folder such as `/mnt/backup`, that folder stays when the disk is gone, and the engine would then write to the disk of the machine without a word. So, with the disk connected, make a folder on it first with `mkdir /mnt/backup/safe`, and use `/mnt/backup/safe/bagang`: without the disk, the backup then fails, and you can see it. If `mkdir` answers `Permission denied`, run `sudo mkdir /mnt/backup/safe` and then `sudo chown "$USER" /mnt/backup/safe`.
2. **Look whether you have a settings file.** On macOS:

   ```bash
   cat ~/Library/Application\ Support/bagang/settings.json
   ```

   On Linux:

   ```bash
   cat ~/.local/share/bagang/settings.json
   ```

   `No such file or directory` means that you have none yet, which is normal.
3. **Write the settings file,** with your own path in place of `/Volumes/Backup/bagang`. This replaces the whole file, so if step 2 showed a `port`, write it too, as in `{"port": 12600, "backups_folder": "/Volumes/Backup/bagang"}`. On macOS:

   ```bash
   echo '{"backups_folder": "/Volumes/Backup/bagang"}' > ~/Library/Application\ Support/bagang/settings.json
   ```

   On Linux:

   ```bash
   echo '{"backups_folder": "/mnt/backup/safe/bagang"}' > ~/.local/share/bagang/settings.json
   ```

   For the practice server, which has a port:

   ```bash
   echo '{"port": 12508, "backups_folder": "/Volumes/Backup/bagang-sandbox"}' > ~/bagang-sandbox/settings.json
   ```
4. **Restart the server,** as [above](#start-stop-and-restart-the-server). If it does not start, look for a typing mistake with the `cat` command of step 2, and write the file again.
5. **Check it.** Run `bagang backup`. After `"file":` you see the new folder.

Backups already made stay in the old folder: move them yourself if you want to.

**When the disk is not connected,** `bagang backup` answers `backups_unreachable`. The daily backup fails too, and is tried again every 15 minutes. `bagang status` shows the last failure in `last_failure`, and it stays there after a later backup works: compare its time with `last_backup_at`.

**When the disk is full,** `bagang backup` answers `disk_full` and names the folder that has no room. No backup was made, and your database and earlier backups are unchanged. If the message names a new backup that stays, the disk filled up at the last moment and that file may not be complete: delete it. Free space on that disk, then run the command again.

## Which backups are kept

| Name starts with | Made | Kept |
|---|---|---|
| `bagang-backup-` | every day, and by `bagang backup` | the newest 14 |
| `bagang-before-restore-` | before each restore | the newest 3 |
| `bagang-before-upgrade-` | before an upgrade changes the database | the newest 3 |

Fourteen is a number of backups, not of days: if you make 14 by hand today, the older daily ones are gone. To keep one for good, copy it to another folder on an encrypted disk. The engine checks each new backup before it keeps it. When the disk for backups is missing, the last two kinds are written to the data folder.

## Restore a backup

A restore changes the server your window points at. For the installed server, use a window where `BAGANG_DATA_DIR` is not set. Never restore a practice backup there.

1. **Find the file.** `bagang backup` prints the path of the one it makes. To list the others, on macOS run `ls ~/Library/Application\ Support/bagang/backups`, and on Linux `ls ~/.local/share/bagang/backups`, or list your own backups folder. The practice server's are in `~/bagang-sandbox/backups`. The full path is the folder, a `/`, and the name. The name holds the time in UTC.
2. **Run the restore** while the server runs. Write the full path, without `~`, in quotes:

   ```bash
   bagang restore "/Volumes/Backup/bagang/bagang-backup-20261224T101500.123Z.db"
   ```

   It starts at once, unless it would lose a bank connection made after the backup. Then it names the connection and asks: answer `yes` to go on, and anything else changes nothing. A lost connection stays live at Plaid, and is not given back on the Trial plan.
3. **Read the answer.** `before_restore` names the backup made of your database just before the restore. `active_keys` lists every agent key that works now: remove each one you do not want with `bagang key remove <id>`. If `bank_keys_warning` holds text, no Plaid keys are stored, so no bank is read: run `bagang bank keys`.

What a restore does:

- Every change made after the backup is lost. The server needs no restart.
- An agent key made after the backup stops working. Create a new one, with a name that no key has had.
- An agent key you had removed stays removed, but only when you restore over the database in which you removed it. **On a new machine, after a lost disk, or in an empty data folder, a key you removed after the backup works again.** Anyone who still has that key can use it. Look for it in `active_keys` and remove it again.
- Your stored Plaid keys stay as they are.

A restore needs free space for a copy of the backup file and for a new backup of your database. When there is not enough, it answers `disk_full`, names the full folder, and changes nothing: your database and every earlier backup stay as they were. If the message names a new backup that stays, that is the backup of your database this restore made first. Free space there, then run the restore again.

Close any other program that has the database open, such as a database viewer, before you restore. While one is reading it, the restore may be refused, and the log names the reason.

A restore is refused with `sign_in_waiting` while a bank sign-in is open. The message says what to do; [When a sign-in does not finish](#when-a-sign-in-does-not-finish) says more.

## Move to a new machine

1. On the old machine, run `bagang backup` and copy the file to the new one over a safe way, such as an encrypted disk. Then [remove](../README.md#remove) Bagang there, so that only one machine reads your bank. That keeps the old data folder: delete it only when the new machine works.
2. On the new machine, [install](../README.md#install) the same version or a newer one, and [restore the backup](#restore-a-backup).
3. **Read `active_keys` in the answer.** The new machine does not know which agent keys you removed after the backup, so those work again. Remove them.
4. Run `bagang bank keys`: a backup holds no Plaid keys, and no bank is read without them. The answer of the restore says so in `bank_keys_warning`. Use the same environment as before.
5. Set the [backups folder](#backups-on-another-disk) again, and your own `port` if you had changed it: a backup holds no settings.
6. Run `bagang sync-status --owner`, and [repair](../README.md#8-repair-or-remove-a-connection) a connection that needs it.

## When a sign-in does not finish

**A real bank with `v0.0.5`:** when its connection was removed or has ended, do not connect it again. Totals can then be too high or too low: see [Status](../README.md#status). The bank is no longer read, and its posted purchases stay counted. Leave it like that until a later version allows a new connection.

**First look whether it worked.** The server can finish a sign-in without the command.

- **A new bank:** run `bagang sync-status --owner`. If the accounts of that bank are listed there with `"removed_at":null`, the bank is connected: do not connect it again. The list comes in pages: while `cursor` is not `null`, read on with `bagang sync-status --owner --cursor <cursor>`.
- **A repair:** the accounts were there before, so they say nothing. Run `bagang sync-status --owner`. While `needs_repair` is `true` for that connection, the repair has not worked, and the bank is tried again only every 4 hours. If `removed_at` holds a time, the connection has ended and cannot be repaired: connect the bank again, but only the practice bank. If you repaired because of the text in `error`, a repair that worked clears it: look again after the next read. If you repaired because of a `consent_warning`, look again after the next read: the engine then asks Plaid when the consent ends.

If it did not work, find your case below. **"The same command"** is `bagang bank connect` for a new bank, and `bagang bank repair <connection>` for a repair. Never use `connect` to repair a bank: it starts a second connection.

| What happened | What to do |
|---|---|
| You closed the window, or the command stopped. | Run the same command again. It shows the same address until the time of that address ends. After that, it can answer `sign_in_waiting` until the server ends the sign-in: see that row below. |
| You closed Plaid's page. | The command still waits. Open the same address again. Cancel only if you had not finished at the bank. |
| `The sign-in ended because it failed at Plaid`, or `The sign-in ended: it was cancelled` with more words | That sign-in is over. Read the error code if there is one. For a new real bank, read the last point below first. Then run the same command again and open the new address. After a repair, the message names a removed connection as one possible cause. Run `bagang bank connect` only when `bagang bank repair` answers `connection_removed`, and only for the practice bank. |
| `The sign-in ended: Plaid reported it finished` with more words | Plaid sent no result that Bagang can use within 30 seconds of the finish, so the bank is not connected in Bagang, but Plaid may still count a connection. For a new real bank, read the last point below first. Then run `bagang bank connect` again and open the new address. |
| `The sign-in ended with no connection` | Its address ran out, or Plaid gave no usable result. For a repair, run the same command again: your connection is kept, unless it answers `connection_removed`. For a new bank, read the last point below first: if you had finished at the bank, Plaid may still count a connection that is not connected in Bagang. |
| `plaid_trial_connection_limit`, or `The sign-in ended: the connection limit of Plaid's Trial plan is reached` | The 10 connections of Plaid's Trial plan are used, so no bank can be added. Do not try again. Removing a bank gives no connection back, and Plaid asks for a paid plan to add more banks. |
| `bank_already_connected` | That bank is connected already. Use `bagang bank repair <connection>` if it stopped working. If the repair keeps failing, leave a real bank as it is. Only for the practice bank, the last way is to remove it and connect it again: read [Add an account of a connected bank](#add-an-account-of-a-connected-bank) first. |
| `sign_in_waiting` | A sign-in is still open: another one, or this one after its address ran out. The message says which step fits. If its address still works, open it and finish, or cancel as below. If Plaid has already made the connection, run `bagang bank connect` to finish it, and answer any question it asks. If its address ran out and you had not finished at the bank, cancel it. If you had finished, do not cancel: the server asks Plaid for the result until about six hours after the address ran out, but only while the Plaid keys are stored. Until then a look cannot show that it failed. Look first whether it worked, as described above. Start the same kind of sign-in again only if the look shows that this one did not work: `bagang bank connect` for a new bank, `bagang bank repair <connection>` for a repair. |

- **Always open the newest address,** and only until the time shown with it. Plaid's page may still open at an old one, but the engine does not keep a sign-in finished there.
- **To give up,** run `bagang bank cancel <id>` with the number the command printed. If that is refused with `sign_in_not_waiting`, read the message. `is answering` means that Plaid has made the connection: run `bagang bank connect` again to finish it, and answer any question it asks. `is finished` means that it worked: look with `bagang sync-status --owner`, and do not connect the bank again. Only the practice bank can be connected again, when `removed_at` holds a time there. `is expired` means that it is over: look with `bagang sync-status --owner` before you connect again. If you do not want the bank, [remove](../README.md#8-repair-or-remove-a-connection) it afterwards.
- **A sign-in that ended without connecting the bank can still give access to it.** When Plaid had already made the connection, Bagang can keep its access token in the database until Plaid has removed the connection. Bagang tries the removal again while the server runs with your Plaid keys stored. The log line `the connection was removed at Plaid` shows that it is done. Do not delete the data folder before that: the token in it is what ends the connection. Do not count on a backup for this: a restore does not bring back the token of a sign-in that was still open when the backup was made. If a line says instead that the engine cannot remove the connection, Plaid may still hold it.
- **Always keep the data folder and every backup private.** They hold all your transactions and your bank tokens, and can also hold the token of such a sign-in.
- **For a new real bank, look at Plaid before you try again:** each new sign-in that Plaid finishes can use one of the ten connections. Plaid's [Dashboard homepage](https://dashboard.plaid.com/overview) shows how many you have used. If the sign-in has ended, the number went up, and `bagang sync-status --owner` does not show the bank with `"removed_at":null`, that connection is lost. When the bank is not listed there at all, Bagang holds no account and no purchase of it, and you can connect the bank again: that uses one more of the ten. What Bagang did with it is in the `logs` folder, in the files from the day of that try on, in the lines with `sign_in` or `connect_bank`.

## What sync-status shows

`bagang sync-status --owner` needs no key. An agent reads the same with `bagang sync-status` and a `read-only` or `full` key. It lists 50 accounts at a time.

Each account has `latest_posted_date`: the newest posted date among its counted transactions, or `null` when it has none. A pending transaction does not set it. Compare it with what your bank's app shows: an old date can mean that purchases are missing, or only that the account had none.

Besides the fields in [step 5](../README.md#5-watch-the-first-sync), each `connection` has:

| Field | What it means |
|---|---|
| `consent_expires_at` | When your permission at the bank ends, if the bank sets an end. |
| `consent_warning` | A warning in words, from 14 days before that end. Repair the connection before then. |
| `removed_at` | When the connection ended, or `null`. Either you removed it, or Plaid no longer knows it. The bank is then no longer read. |

From `v0.0.5` on, each account also has `not_listed_warning`. It is `null`, or a warning that the bank's lists have left this account out for more than 24 hours. Its new purchases and refunds can then be missing, and the totals can be too low or too high. While the connection has a `not_updating_warning`, this field is `null`, because the list itself can then be old. The account may be unticked, closed, or replaced at the bank. What Bagang already has stays counted. The warning goes away by itself when the bank lists the account again.

If you no longer use that account, close it in Bagang: `bagang account close <account>`, with the account's own `id`. Its purchases stay counted. If the bank lists it again later, Bagang opens it again.

After the accounts you see:

- `backups`: the last backup that worked, and the last one that failed.
- `refused`: transactions from the bank that Bagang could not take in. Each, also a refund or a deposit, can be missing from the totals or counted with an earlier amount and date, so totals can be too low or too high. Normally this list is empty. The reason `not_usd` counts transactions that are not in US dollars, or that the bank sent without a currency code. No total includes them, except for the earlier amount of one that was taken in as US dollars before. An entry of a bank you removed stays in this list, and after you connect that bank again it may have sent the same transaction once more.

**When a bank is read:** within about a minute after you connect it, every 2 minutes while its older purchases come in, and then about every 4 hours. After a failure, that bank alone is tried again after 15 minutes. A bank that needs a repair is tried again every 4 hours, in case the sign-in works again without a repair, for example after you signed in again in another app.

## Add an account of a connected bank

A repair cannot add an account yet ([#643](https://github.com/quiet-node/bagang/issues/643)).

**A real bank with `v0.0.5`:** leave the account out. Its purchases are not counted. Do not remove the bank to add it, because totals can then be too high or too low: see [Status](../README.md#status).

**Only the practice bank** may be removed and connected again. Do not connect it a second time: remove the connection first, as below.

**Read this first.** The removal cannot be undone. Purchases can count twice in the cases named below.

1. `bagang bank remove <connection>`. It shows the bank that ends and asks `Remove this bank?`. Check the name, then answer `yes`. Any other answer removes nothing.
2. `bagang bank connect`, and on the bank's page tick **every** account to share, the earlier ones too.
3. For each account, the command can ask whether it is one that you closed. Answer `y` when it is the same account, or the number of the right one when it lists several.

What this does:

- Posted purchases and their categories stay, and stay counted.
- Pending purchases of the old connection no longer count. The new connection reports those that are still pending.
- With the right answer in step 3, a purchase that both connections report counts once. The question comes only when the bank's name and the last four digits are the same as before. Without it, the account counts as a new one, and purchases can count twice.
- A purchase whose amount or date the bank changed in between can count twice. One that the bank took back in between stays counted.
