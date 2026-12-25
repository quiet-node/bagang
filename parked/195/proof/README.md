# Proof of the README on new machines (#195, part 1)

Scripts and workflow of the throwaway branch `throwaway/195-readme-proof` (deleted). Every folder and key in them is made up. No secret, read permission only.

## Run it again

1. New throwaway branch and worktree. Put the scripts in `.github/proof/`, `throwaway-readme-proof.yml` in `.github/workflows/`.
2. In the workflow set the branch name under `on: push` and `MAIN_SHA` (the commit whose program is built).
3. Commit and push. The push starts the run.
4. Read the lines `PROOF OK` and `PROOF FAIL` in the job logs.
5. Delete the branch and the artifacts afterwards.

For the real v0.0.3, change first: the newest release is written as `v0.0.2` in `readme.sh`, `upgrade.sh`, and `lib.sh` (`install_newest`, `install_main`). `readme.sh` runs only the steps v0.0.2 can do. `upgrade.sh` compares against schema 2 and puts main's build in place of the release (`install_main`); with v0.0.3 published, the README's command alone does the upgrade, in the default folder. So the last section of `upgrade.sh` starts from an installed v0.0.2, and `install_main` there becomes `install_newest`.

## What each part proves

| File | Proves |
|---|---|
| `readme.sh` | (a) install.sh word for word, (b) README steps 1, 2, 6, 7, (e) key, MCP, Claude Code, then Remove, with the release |
| `main.sh` | (a) install.sh unchanged with a build of main in its place, (b) steps 1, 2, 5, 6 up to the Plaid keys, (e), (d) backup and restore on the same machine |
| `upgrade.sh` | v0.0.1 to v0.0.2 by the installer; (c) v0.0.2 folder to main; the way back by hand and as the owner does it |
| `restore.sh` | (d) the backup of the other system restored into an empty folder |
| `db.py` | reads every row of every table and compares before and after |
| `clean.sh` | makes the one Mac machine new again between parts |

## Runs (product code of main 9b6b4f2)

- 51724146343: first try, Linux README part passed, Mac machines never came.
- 51724784493: Linux upgrade and way back passed. Red: two faults of the proof (expected text, database reader on macOS).
- 51728839052 (commit 0ce0a8f), all passed over its attempts: Linux complete, Mac complete, restore in both directions. Its last Mac attempt is red only at `Make the machine new again`: `clean.sh` moved a program onto a folder of the same name.

Outside faults seen: 503 on install.sh; 403 on the list of releases (60 anonymous requests an hour for each address, Mac machines share one); no Mac machine assigned.

**Changed after the last run, never run on GitHub:** `clean.sh` (the name clash) and `install_newest` in `lib.sh` with its callers (uses the README's form with a version when the list of releases is refused).

## Unproven

- The real v0.0.3: its download, and the upgrade of the default folder on port 12507. Main ran as a development build with its own folder and port.
- Every bank step: `plaid-sandbox.yml` and the owner's trial cover them.
- An upgrade of stored purchases: v0.0.2 cannot hold any.
