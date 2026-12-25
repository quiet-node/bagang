# Release 0.0.3, then your real bank

Start only when the release lead says: **ready for the tag**.

## 1. The tag (only you may do this)

```bash
git -C ~/bagang-src fetch origin && git -C ~/bagang-src tag v0.0.3 RELEASE_HASH && git -C ~/bagang-src push origin v0.0.3
```

You see `[new tag] v0.0.3`. Wait until `v0.0.3` is on the [release page](https://github.com/quiet-node/bagang/releases).

**The run is red?** Tell the release lead. If the only reason is that GitHub gave no Mac machine, nothing is lost: open the run on the [Actions page](https://github.com/quiet-node/bagang/actions/workflows/release.yml), press **Re-run jobs**, then **Re-run failed jobs**. Do not make a new tag.

## 2. Upgrade your Mac: before the bank

Use a **new** window.

1. Look at what you have.
   ```bash
   bagang status
   ```
   You see `"version":"0.0.2"`. If you see `command not found`, stop and tell the release lead.
2. **Backup first.** Keep the path you see after `"file":`.
   ```bash
   bagang backup
   ```
3. Upgrade.
   ```bash
   curl -fsSL https://raw.githubusercontent.com/quiet-node/bagang/main/install.sh | sh
   ```
   You see `installed v0.0.3`.
4. Restart the server.
   ```bash
   launchctl kickstart -k gui/$(id -u)/com.github.quiet-node.bagang
   ```
5. Check.
   ```bash
   bagang status
   ```
   You see `"version":"0.0.3"`, and a file name after `"before_upgrade":`. Tell the release lead.

**The way back, only if step 5 fails.** Three commands, one at a time:

```bash
curl -fsSL https://raw.githubusercontent.com/quiet-node/bagang/main/install.sh | sh -s -- v0.0.2
```
```bash
launchctl kickstart -k gui/$(id -u)/com.github.quiet-node.bagang
```
```bash
bagang restore "THE PATH FROM STEP 2"
```

## 3. Your real bank

Follow [Production](https://github.com/quiet-node/bagang#production-your-first-real-bank) in the README, P1 to P5. **Three rules for now:**

- **One bank only.**
- **Tick every account you want counted when you sign in.** One that you add later is not counted yet. `bagang account list` shows the ones that count.
- **Do not remove it and connect it again.** Signing in again with `bagang bank repair` is fine.

**Tomorrow:** run `bagang sync-status --owner`. You see a time from today after `last_ok_at`, and `"error":null`.
