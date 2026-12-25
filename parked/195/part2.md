# Part 2: the texts of the 0.0.3 pull request (#195)

Starts when #412 is merged. Merges only after #31 and #32 are closed. The pull request says "Part of #195".

Apply: run `python3 -I part2.py --write` in the checkout. Without `--write` it only checks. Every old text must be found exactly once, or it stops. Checked on main 9b6b4f2 and on #412 at 23d6d98: both fit.

## Version

- `Cargo.toml` line 3: `0.0.2` to `0.0.3`.
- `Cargo.lock`, package `bagang`: `0.0.2` to `0.0.3`.
- README: the examples of install and status, in the texts below.

## The limits, where the owner reads them

- One bank only.
- Tick every account when connecting. One opened or added later is not counted yet.
- Do not remove the bank and connect it again. Repairing a sign-in is fine.
- Places: Production, before the connect command; beside `bagang bank remove`; the owner guide.

## The changes, old (-) and new (+)

### README.md

````diff
@@ -11,8 +11,10 @@
-Bagang is in early development, and it is **not ready for a real bank yet**. It installs and runs, and bank sync is being tested against Plaid's Sandbox. Releases below 1.0.0 are pre-releases, made to test installing and upgrading ([ADR-0022](docs/decisions/0022-release-pipeline.md)).
-
-**Connect only Plaid's Sandbox for now, never a real bank.** Plaid is the service that reads your bank for Bagang, and the Sandbox is its practice bank. On Plaid's Trial plan, each real connection uses one of ten that are never given back, and the plan is open only to new Plaid teams in the US and Canada. Before you connect a real bank, two things must happen, in this order:
-
-1. The owner's trial of connect, sync, repair and remove in the Sandbox passes ([#31](https://github.com/quiet-node/bagang/issues/31), [#32](https://github.com/quiet-node/bagang/issues/32)).
-2. A release holds the bank features ([#195](https://github.com/quiet-node/bagang/issues/195)).
-
-**The newest release, `v0.0.2`, cannot connect any bank, not even in the Sandbox.** It can do steps 1, 2 and 7 below, and create the key in step 6. It has no `bank`, `account`, `sync-status`, `find` or `overview` command, which the other steps need. To check yours, run `bagang bank --help`: a release without them answers `unrecognized subcommand`.
+Bagang is in early development. **From `v0.0.3` on, you may connect one real bank.** Practice with Plaid's Sandbox first. Releases below 1.0.0 are pre-releases ([ADR-0022](docs/decisions/0022-release-pipeline.md)).
+
+Plaid is the service that reads your bank for Bagang, and the Sandbox is its practice bank. On Plaid's Trial plan, each real connection uses one of ten that are never given back, and the plan is open only to new Plaid teams in the US and Canada.
+
+**Two limits hold with this release:**
+
+- **Connect one bank only.** When you sign in, tick every account of that bank that you want counted: an account you open or add later is not counted yet. `bagang account list` shows the accounts that count. If the bank sends purchases of another account, `bagang sync-status --owner` counts them under `refused` with the reason `unknown_account`, and they stay out of the totals.
+- **Do not remove that bank and connect it again.** Totals can then be too high or too low. When the bank stops working, [repair](#8-repair-or-remove-a-connection) it: that is fine.
+
+`v0.0.2` and older cannot connect any bank. `bagang status` shows your version: if it is older, [upgrade](#upgrade) first.
@@ -36,2 +38,2 @@
-bagang install: downloading bagang-v0.0.2-aarch64-apple-darwin
-bagang install: installed v0.0.2 as /Users/you/.local/bin/bagang
+bagang install: downloading bagang-v0.0.3-aarch64-apple-darwin
+bagang install: installed v0.0.3 as /Users/you/.local/bin/bagang
@@ -64 +66 @@
-Eight steps, all with Plaid's practice bank. **With `v0.0.2`, do only steps 1, 2 and 7, and create the key in step 6.** The rest needs a newer release.
+Eight steps, all with Plaid's practice bank. They need `v0.0.3` or later.
@@ -79 +81 @@
-{"ok":true,"data":{"version":"0.0.2","database_newer":null,"backups":{"last_backup_at":"2026-12-24T10:53:15.742Z","last_failure":null,"before_upgrade":null}}}
+{"ok":true,"data":{"version":"0.0.3","database_newer":null,"backups":{"last_backup_at":"2026-12-24T10:53:15.742Z","last_failure":null,"before_upgrade":null}}}
@@ -264 +266 @@
-**To stop reading a bank for good.** This acts at once, asks nothing, and cannot be undone. Skip it if you only try the steps:
+**To stop reading a bank for good.** This acts at once, asks nothing, and cannot be undone. **With `v0.0.3`, do not remove your real bank to connect it again:** totals can then be too high or too low. Repair it instead. Skip this command if you only try the steps:
@@ -280,3 +282,3 @@
-## Production: your first real bank (not yet)
-
-**Do not do this yet.** Wait until the warning in [Status](#status) is gone and the eight steps above worked for you in the Sandbox. These steps were compared with Plaid's pages on 2026-12-24. Plaid changes its pages, so read them again if you see something else.
+## Production: your first real bank
+
+Do this only with `v0.0.3` or later, and after the eight steps above worked for you in the Sandbox. These steps were compared with Plaid's pages on 2026-12-24. Plaid changes its pages, so read them again if you see something else.
@@ -285,0 +288,2 @@
+- **One bank only, for now, with every account you want counted.** Tick them all when you sign in: one that you open or add later is not counted yet.
+- **Do not remove it and connect it again, for now.** Totals can then be too high or too low. Repairing it with `bagang bank repair` is fine.
````

### docs/owner-guide.md

````diff
@@ -3 +3 @@
-Longer explanations for the person who runs Bagang. The steps from install to a connected bank are in the [README](../README.md#from-install-to-a-connected-bank), which also says **not to connect a real bank yet** and which commands the newest release has.
+Longer explanations for the person who runs Bagang. The steps from install to a connected bank are in the [README](../README.md#from-install-to-a-connected-bank), which also names **the two limits for a real bank**: connect one only, and do not remove it and connect it again.
@@ -182,0 +183,2 @@
+**With `v0.0.3`, do this only with the practice bank, not with your real bank:** see [Status](../README.md#status).
+
````
