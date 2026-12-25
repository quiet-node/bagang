# Trial: a practice bank (#31 and #32)

**No real bank, no real money.** You connect Plaid's made-up bank, repair it, and remove it. Your installed Bagang is not touched.

You need the Plaid **Sandbox** keys: [Keys page](https://dashboard.plaid.com/developers/keys).

**If you see something else than "You see": stop, and send that line to the release lead.** Never send a key.

## Window 1: the server

1. Check that your Mac can build it.
   ```bash
   cargo --version
   ```
   You see `cargo 1.` and more numbers. If you see `command not found`, run the one line on [rustup.rs](https://rustup.rs), open a new window, and do this step again.
2. Get the trial version and build it. This is the slow step.
   ```bash
   git clone https://github.com/quiet-node/bagang ~/bagang-src && git -C ~/bagang-src worktree add ~/bagang-trial COMMIT_HASH && cd ~/bagang-trial && cargo build --locked
   ```
   You see `Finished`.
3. Make an empty practice folder.
   ```bash
   mkdir -m 700 ~/bagang-trial-data && echo '{"port": 12509}' > ~/bagang-trial-data/settings.json
   ```
   You see nothing. That is right.
4. Start the server. **Leave this window open.**
   ```bash
   BAGANG_DATA_DIR=~/bagang-trial-data ~/bagang-trial/target/debug/bagang serve
   ```
   You see `listening on 127.0.0.1:12509`.

## Window 2: everything else

5. Point this window at the practice server.
   ```bash
   export BAGANG_DATA_DIR=~/bagang-trial-data PATH=~/bagang-trial/target/debug:$PATH
   ```
   You see nothing.
6. Store the keys. Answer `sandbox`, then paste the two keys. They stay invisible.
   ```bash
   bagang bank keys
   ```
   You see `"environment":"sandbox"`.
7. **Connect (#31).** Open the address it shows. Choose **First Platypus Bank**. User `user_good`, password `pass_good`. If it asks for a code: `1234`. **Tick every account.** If it asks for a phone: `415-555-0010`, code `123456`.
   ```bash
   bagang bank connect
   ```
   You see `"state":"finished"` and `"connection":1`.
8. **The other kind of bank.** Many banks, such as Chase, send you to their own website. Practice that once: open the new address, choose **Platypus OAuth Bank**, type anything as the login, tick every account.
   ```bash
   bagang bank connect
   ```
   You see `"state":"finished"` and `"connection":2`.
9. **First sync (#32).** Wait one minute.
   ```bash
   bagang sync-status --owner
   ```
   You see a time after `last_ok_at`, and `"error":null`. If you see `"initial_import_running":true`, wait a minute and run it again.
10. Make a key. Copy the text after `"key":`, without the quotes.
    ```bash
    bagang key create trial --kind read-only
    ```
11. Run this alone, paste the key, press Enter. You see nothing.
    ```bash
    read -rs BAGANG_API_KEY && export BAGANG_API_KEY
    ```
12. **See the purchases (#32).**
    ```bash
    bagang find
    ```
    You see made-up purchases with dates and amounts. `1250` means 12.50.
13. **Repair (#31).** Open the address and sign in as in step 7.
    ```bash
    bagang bank repair 1
    ```
    You see `"state":"finished"`.
14. **Remove (#31).** Fine for the practice bank. **Do not do this with your real bank.**
    ```bash
    bagang bank remove 1 && bagang bank remove 2
    ```
    You see `"removed":true` twice. Run `bagang find` again: the purchases are still there.

**Done.** Tell the release lead: "the trial of COMMIT_HASH worked", and **everything that looked odd**, even small things. #31 and #32 are closed on your word.

**Clean up, only after step 14** (before it, the practice connections would stay open at Plaid). Close both windows, open a new one:

```bash
rm -rf ~/bagang-trial ~/bagang-trial-data && git -C ~/bagang-src worktree prune
```
