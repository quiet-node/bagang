# Practice run before 0.0.3: what is shown, what is not (#195)

State of 2026-12-25. Lines are of the joint tree e0b21df (`origin/trial/329-real-tree`). No code was changed, nothing was run with a secret.

Sources:

- **P1** = the README proof run 51728839052 (main 9b6b4f2, Linux and macOS).
- **SB** = `plaid-sandbox.yml`, last run 51528051869 on 5595c98: legs setup, connect, first_sync, pending_posts, restore, repair, remove all `ok`. It is **older than #421, #428 and #433**, which touched the bank code, so it must run again (ADR-0013 decision 4).
- **MAC** = nightly macOS run 51688431835 on b58b372: all tests green on macOS, 1505 library tests and 142 engine tests, the stand-in tests among them. Not yet on #428, #433, #412, #413.

## owner-trial.md

| Step | Evidence | Shown? |
|---|---|---|
| 1-2 build | MAC builds with the pinned compiler; P1 built main on macOS | yes; not on the owner's own Mac |
| 3-5 folder, server, window 2 | P1 on macOS, in bash | yes; the lines in zsh (the Mac's own shell): **not shown** |
| 6 `bank keys` | tests/engine/stand_in.rs:164 (real program, stand-in for Plaid); tests/engine/bank.rs:101; Plaid's own answer: SB `setup`, `connect` | yes, as parts |
| 7 `bank connect` | src/sign_in/tests.rs:208; tests/engine/stand_in.rs:164; SB `connect` takes its token from the Sandbox, not from the page | **a person on Plaid's page: not shown** |
| 8 bank with its own website | none; new step of 2026-12-25 | **not shown**, this step shows it |
| 9 first sync | SB `first_sync`; src/scheduler/tests.rs:382 (asks again after 2 minutes while history loads); src/sync/tests.rs:822 (`last_ok_at`, `error`) | yes, as parts |
| 10-11 agent key | P1 | yes; `read -rs` in zsh: not shown |
| 12 `find` | tests/engine/operations.rs:795 (stored rows); SB stores real Sandbox purchases, but calls no `find` | yes, as parts |
| 13 `bank repair` | src/sign_in/tests.rs:813; src/sync/tests.rs:680 and 769; SB `repair` ends once Plaid made the page | **the finished repair: not shown.** See the risk below |
| 14 `bank remove` | src/ops/bank/tests.rs:902; SB `remove` | yes |

**Step 13. This risk is closed on main since #444 (8afd563), which is newer than e0b21df: a finished repair with no public token now ends as finished.** The text below is the state at e0b21df. Plaid's documentation does not say what `/link/token/get` returns after a successful repair (read again today; open criterion of #15). The answer file `link_token_get_repaired.json` is written by hand. src/plaid/link.rs takes "finished, no `exit`" as success, with or without a token, so most shapes work. One would not: an `on_success` whose `public_token` is null makes the whole answer unreadable, and the repair would wait until it expires. Only a person on the page can show it.

## owner-release.md

| Step | Evidence | Shown? |
|---|---|---|
| 1 tag | release.yml made v0.0.2 (48246712477); its newer jobs never ran on a tag | first run is the tag itself; publish is last, so a red run is safe |
| 2.1-2.5 upgrade | P1 (c): schema 2 to 22, 20 rows, 0 lost, macOS and Linux | yes with a development build; the real download, default folder and port 12507: **only after the tag** |
| way back | P1 (c): 0 rows lost or changed | yes |
| 3 real bank | keys, sign-in and first sync as above | Production itself: only the owner can show it |
| 3, a bank with its own website (Chase and others) | none; src/plaid/sandbox.rs:25 names a bank without it; README P5 says it was never tried | **not shown** |

## Six points checked on their own

| Point | Evidence | Shown? |
|---|---|---|
| macOS | MAC and P1 | yes, except the bank steps as a whole |
| Browser page | none | no: trial steps 7, 8 and 13 |
| Sign-in repair | see step 13 | finish not shown |
| Restart between two syncs | tests/engine/stand_in.rs:254 restarts the server with a bank and sees calls to Plaid; src/scheduler/tests.rs:90 and 552 (due times are stored) | **no run that syncs, restarts, syncs again and counts** |
| Restore on a new machine with a bank | SB `restore` (same machine, counted once); tests/engine/restore.rs:218 and src/ops/restore/tests.rs:194 (warning); P1 (d) without a bank | **not shown as a whole** (restore, `bank keys`, next sync) |
| Purchases of an unknown account | src/ops/sync_status/tests.rs:370, 488, 725, on rows written by the test | **not from a sync through to the command** |

## What to do about each "not shown"

| # | Gap | Cheapest way | Before the release? |
|---|---|---|---|
| 1 | Bank code changed since the last Sandbox run | Start `plaid-sandbox.yml` once on main after #412 and #413 are merged. About 5 minutes. It uses the repository secrets | **Yes** |
| 2 | Sign-in and repair finished by a person | Trial steps 7 and 13, words as they are | **Yes**, it is the trial |
| 3 | Bank with its own website | Trial step 8 of owner-trial.md (added 2026-12-25) | **Yes**: a failed try can cost one of ten connections |
| 4 | Restart between two syncs; new machine with a bank; unknown account; repair and remove; trial page in zsh on macOS | One throwaway run without any secret: `plaid_stand_in` in `settings.json` and a small made-up Plaid in Python, plan below | **Yes**: a restore or a restart is normal life with one bank |
| 5 | Real 0.0.3 download and upgrade in the default folder | owner-release.md steps 2.1 to 2.5, before the bank | No, only possible after the tag; it stands before the bank |
| 6 | Second sync of the real bank, 4 hours later | One line for the owner, words below | No, after the release |
| 7 | Upgrade of a database with a bank in it | #379 | No: matters for the release after 0.0.3 |

### Words for gap 6 (end of owner-release.md)

> **Tomorrow:** run `bagang sync-status --owner`. You see a time from today after `last_ok_at`, and `"error":null`.

### Plan for gap 4

Throwaway branch, one Linux and one Mac machine, no secret, read permission only, deleted afterwards. The program is a development build of the commit that will be released. The made-up Plaid is one Python file that answers from `tests/fixtures/plaid/` and switches scene by a file.

1. macOS: every command of owner-trial.md steps 3 to 14, word for word, in zsh. Only `settings.json` also names the stand-in.
2. First sync with history still loading, then **stop and start the server**, then the next sync brings one new purchase and one pending that posts. Expect each counted once, totals exact.
3. A purchase of an account the bank does not list. Expect `refused` with `unknown_account`, total unchanged.
4. The login expires: `needs_repair` is true. `bagang bank repair 1`: finished, next sync works.
5. Backup, then restore into an empty folder on the **other** machine, `bank keys`, next sync. Expect 0 lost, 0 counted twice.
6. `bank remove 1`: purchases stay.

The next sync normally comes after 4 hours. "History still loading" makes it 2 minutes, a repair makes it the next check. It does not show Plaid's page or Plaid's own answers: gaps 1 to 3 do.

### Results for gap 4, on e0b21df (2026-12-25)

Runs 51753591889 (first) and 51758206042 (repeat, scripts corrected). Amounts in cents. Scripts: `practice/`.

| Part | Linux | macOS |
|---|---|---|
| Server stopped and started between two reads: 7210, then also -150000, nothing twice | green, both runs | green in the repeat; the first run stopped at `bank keys` |
| Purchase of an unknown account: `unknown_account` 1 in sync-status, in no total | green, both runs | green in the repeat; the first run stopped at `bank keys` |
| Pending purchase posts and counts once; expired login, repair, remove; purchases stay | green, both runs | green in the repeat; the first run stopped at `bank keys` |
| Backup of the Linux machine restored on the Mac: missing keys named, 0 lost, next read counts each once | made the backup | first run green; repeat green |
| owner-trial.md steps 3 to 14, word for word, in zsh | green, both runs | green in the repeat; the first run stopped at step 6 |

**The two stops on the Mac in the first run**, both `plaid_unreachable` at `bank keys`:

- One-bank part: cause shown by the times. The made-up Plaid was called 248 ms after its start; it needs about 600 ms to its first answer on a Mac.
- Trial step 6: cause **not proven**. The made-up Plaid had been started about 7 seconds or more before, and the answer came after about 10 more, which fits the engine's connect limit (`src/plaid.rs:34`). A slow name lookup was suspected in Python's own web server, with the port taken and nobody listening. The repeat measured that lookup at 0.047 s on another Mac, so that is not confirmed. In the repeat the lookup is gone and the script waits for a first answer: `bank keys` then answered in 0.4 s. One green Mac run stands behind it; the run on main is the second.

The Mac job of the repeat was first cancelled by GitHub (no Mac runner in 15 minutes, no step ran) and then started again.

Not shown: Plaid's own page and answers (the made-up Plaid sends the repository's hand-written ones), the change from "history loading" to "loaded" within the one-bank part (the trial part starts with a loaded history), and a backup made on a Mac and restored on Linux.

## Blocks the release, and is not a test

- #31 and #32 no longer wait for #375 (tickets edited on 2026-12-25). Close #31 only after #412: until then ADR-0013 on main still says that #375 comes before the first bank.
- #338 and #407 are open with the label `money-loss`, and release.yml accepts only #311, #432 and #436.
- #15 is open; its repair criterion is answered by trial step 13.

## Part 2 patch

`part2-e0b21df.patch`: README.md, docs/owner-guide.md, Cargo.toml, Cargo.lock. Checked with `git apply --check`: fits e0b21df and main 8afd563. #412 at 23d6d98 is inside e0b21df. Not committed, not pushed, not built.
