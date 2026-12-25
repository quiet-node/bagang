"""Applies the 0.0.3 text to README.md and docs/owner-guide.md in the current folder. Each old text must be there exactly once."""
import re
import sys

LIMITS = """**Two limits hold with this release:**

- **Connect one bank only.** When you sign in, tick every account of that bank that you want counted: an account you open or add later is not counted yet. `bagang account list` shows the accounts that count. If the bank sends purchases of another account, `bagang sync-status --owner` counts them under `refused` with the reason `unknown_account`, and they stay out of the totals.
- **Do not remove that bank and connect it again.** Totals can then be too high or too low. When the bank stops working, [repair](#8-repair-or-remove-a-connection) it: that is fine."""

readme = [
    ("""Bagang is in early development, and it is **not ready for a real bank yet**. It installs and runs, and bank sync is being tested against Plaid's Sandbox. Releases below 1.0.0 are pre-releases, made to test installing and upgrading ([ADR-0022](docs/decisions/0022-release-pipeline.md)).""",
     """Bagang is in early development. **From `v0.0.3` on, you may connect one real bank.** Practice with Plaid's Sandbox first. Releases below 1.0.0 are pre-releases ([ADR-0022](docs/decisions/0022-release-pipeline.md))."""),
    ("""**Connect only Plaid's Sandbox for now, never a real bank.** Plaid is the service that reads your bank for Bagang, and the Sandbox is its practice bank. On Plaid's Trial plan, each real connection uses one of ten that are never given back, and the plan is open only to new Plaid teams in the US and Canada. Before you connect a real bank, two things must happen, in this order:

1. The owner's trial of connect, sync, repair and remove in the Sandbox passes ([#31](https://github.com/quiet-node/bagang/issues/31), [#32](https://github.com/quiet-node/bagang/issues/32)).
2. A release holds the bank features ([#195](https://github.com/quiet-node/bagang/issues/195)).

**The newest release, `v0.0.2`, cannot connect any bank, not even in the Sandbox.** It can do steps 1, 2 and 7 below, and create the key in step 6. It has no `bank`, `account`, `sync-status`, `find` or `overview` command, which the other steps need. To check yours, run `bagang bank --help`: a release without them answers `unrecognized subcommand`.""",
     """Plaid is the service that reads your bank for Bagang, and the Sandbox is its practice bank. On Plaid's Trial plan, each real connection uses one of ten that are never given back, and the plan is open only to new Plaid teams in the US and Canada.

""" + LIMITS + """

`v0.0.2` and older cannot connect any bank. `bagang status` shows your version: if it is older, [upgrade](#upgrade) first."""),
    ("bagang install: downloading bagang-v0.0.2-", "bagang install: downloading bagang-v0.0.3-"),
    ("bagang install: installed v0.0.2 as", "bagang install: installed v0.0.3 as"),
    ("""Eight steps, all with Plaid's practice bank. **With `v0.0.2`, do only steps 1, 2 and 7, and create the key in step 6.** The rest needs a newer release.""",
     """Eight steps, all with Plaid's practice bank. They need `v0.0.3` or later."""),
    ('{"ok":true,"data":{"version":"0.0.2"', '{"ok":true,"data":{"version":"0.0.3"'),
    ("""**To stop reading a bank for good.** This acts at once, asks nothing, and cannot be undone. Skip it if you only try the steps:""",
     """**To stop reading a bank for good.** This acts at once, asks nothing, and cannot be undone. **With `v0.0.3`, do not remove your real bank to connect it again:** totals can then be too high or too low. Repair it instead. Skip this command if you only try the steps:"""),
    ("## Production: your first real bank (not yet)", "## Production: your first real bank"),
    ("""**Do not do this yet.** Wait until the warning in [Status](#status) is gone and the eight steps above worked for you in the Sandbox. These steps""",
     """Do this only with `v0.0.3` or later, and after the eight steps above worked for you in the Sandbox. These steps"""),
    ("""Know this first:

""", """Know this first:

- **One bank only, for now, with every account you want counted.** Tick them all when you sign in: one that you open or add later is not counted yet.
- **Do not remove it and connect it again, for now.** Totals can then be too high or too low. Repairing it with `bagang bank repair` is fine.
"""),
]
guide = [
    ("""which also says **not to connect a real bank yet** and which commands the newest release has.""",
     """which also names **the two limits for a real bank**: connect one only, and do not remove it and connect it again."""),
    ("""**Read this first.** The removal cannot be undone""",
     """**With `v0.0.3`, do this only with the practice bank, not with your real bank:** see [Status](../README.md#status).

**Read this first.** The removal cannot be undone"""),
]
for name, changes in (("README.md", readme), ("docs/owner-guide.md", guide)):
    text = open(name).read()
    for old, new in changes:
        if text.count(old) != 1:
            sys.exit(f"{name}: found {text.count(old)} times: {old[:80]}")
        text = text.replace(old, new)
    if "--write" in sys.argv:
        open(name, "w").write(text)
    print(name, "ok", len(re.findall("0\\.0\\.2", text)), "mentions of 0.0.2 left")
