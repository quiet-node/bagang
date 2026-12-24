"""Runs one job of the trial and fails unless it proves what it is for.

A green job passes only when every test the filter names ran and passed. A red job passes only when every named test ran and failed with the expected numbers.
A history job passes only when every history of its file ran, and none gave another total than the file says. A refused correction is counted apart.
"""

import os
import re
import subprocess
import sys

C = "storage::sync::tests::correct::"
LOOK = ["the_engine_counts", "trace_histories"]
RANDOM = ["corrections_of_", "corrections_among_", "no_order_of_"]
LISTED = C + "corrections_of_accounts_listed_side_by_side_keep_what_each_still_reports"
AMONG = C + "corrections_among_accounts_the_bank_moves_purchases_between_count_each_once"
THREE = C + "corrections_of_three_connections_count_what_each_account_was_told"
ORDER = C + "no_order_of_corrections_syncs_and_imports_loses_a_purchase"
PENDING = {
    C + "a_purchase_sent_again_as_pending_leaves_the_removed_banks_one_once_corrected": ("[0, 0, 0]", "[0, 10000, 0]"),
    C + "a_purchase_sent_again_as_pending_leaves_the_replaced_accounts_one_once_corrected": ("[0, 0]", "[0, 10000]"),
    C + "a_purchase_sent_as_pending_before_the_other_connection_was_removed_leaves_that_ones_purchase": ("[10000, 0, 10000]", "[10000, 10000, 10000]"),
    C + "a_purchase_that_was_pending_when_its_connection_was_removed_stays_uncounted_after_a_correction": ("[0, 10000, 10000]", "[0, 0, 0]"),
}
bad = []


def fail(why):
    bad.append(why)
    print("NOT PROVEN:", why)


def run(variant, args, env):
    """The output of the variant's tests. A missing program ends the job."""
    # `old` is the same program with the replay from before the fix, and `sw` is it with single rules switched off.
    program = f"bin/tb_{'fin' if variant in ('old', 'sw', 'read') else variant}"
    env = {**env, "PENDING": "old"} if variant == "old" else env
    env = {**env, "READ": "1"} if variant == "read" else env
    if not os.path.isfile(program):
        sys.exit(f"NOT PROVEN: the program {program} is missing")
    os.chmod(program, 0o755)
    done = subprocess.run([program, *args], env={**os.environ, **env}, capture_output=True, text=True, errors="replace")
    return done.returncode, done.stdout + done.stderr



def results(variant, filters, skip=(), env=None, more=()):
    """What each test the filters name did, after checking that all of them ran."""
    args = [*filters, *(word for name in skip for word in ("--skip", name)), *more]
    _, listed = run(variant, [*args, "--list"], {})
    names = set(re.findall(r"^(\S+): test$", listed, re.M))
    if not names:
        fail(f"{variant} {filters}: no test has this name")
    code, text = run(variant, args, env or {})
    done = dict(re.findall(r"^test (\S+)(?: - should panic)? \.\.\. (ok|FAILED|ignored)", text, re.M))
    missing = names - set(done)
    if missing:
        fail(f"{variant} {filters}: did not run: {sorted(missing)}")
    said = {name: text.split(f"---- {name} stdout ----", 1)[-1].split("\n---- ", 1)[0] for name, what in done.items() if what == "FAILED"}
    print(f"{variant} {env or ''} {filters}: {len(names)} named, {len(done)} ran, {len(said)} failed, exit {code}")
    return code, done, said


def green(filters, skip=(), env=None):
    code, _, said = results("fin", filters, skip, env)
    for name, text in said.items():
        print(name, text[:4000])
    if code or said:
        fail(f"{filters}: {len(said)} failed, exit {code}")


def numbers(text):
    found = re.search(r"left: (.*)\n\s*right: (.*)", text)
    return found.groups() if found else (None, None)


def red(variant, expected, env=None):
    for name, wanted in expected.items():
        _, done, said = results(variant, [name], env=env, more=["--exact"])
        got = numbers(said.get(name, ""))
        print("  ", name.removeprefix(C), done.get(name), got)
        if done.get(name) != "FAILED" or got != wanted:
            fail(f"{variant}: {name} should fail with {wanted}")


def red_assert(name, assertion, env):
    """The test must fail at this plain assertion once the switch takes the fix away."""
    _, done, said = results("sw", [name], env=env, more=["--exact"])
    print(said.get(name, "")[:600])
    if done.get(name) != "FAILED" or f"assertion failed: {assertion}" not in said.get(name, ""):
        fail(f"{name} should fail at {assertion}")


def red_random(variant, name, env, word):
    """The random test must fail on a total, with a history that holds `word`."""
    _, done, said = results(variant, [name], env={"PROPTEST_CASES": "600", **env}, more=["--exact"])
    text = said.get(name, "")
    print(text[-3500:])
    smallest = text.split("minimal failing input", 1)[-1]
    if done.get(name) != "FAILED" or "minimal failing input" not in text or None in numbers(text) or not re.search(word, smallest):
        fail(f"{variant}: {name} should find a wrong total in a history with {word}")


def histories(variant, file, faulty=False):
    """Every history of the file must run. The new code may give no other total, and the `faulty` old code must give one, or exactly the number that `faulty` is; None only counts."""
    path = f"kit/hist/{file}.txt"
    count = len([one for one in open(path).read().split("\n\n") if one.strip()])
    total = wrong = 0
    for part in ("0", "1"):
        _, text = run(variant, ["the_engine_counts_what_the_model_counts", "--nocapture"], {"MODEL_PART": part, "MODEL_HISTORIES": path})
        found = re.search(r"histories (\d+), totals compared (\d+), different (\d+)", text)
        if not found:
            fail(f"{file} half {part}: no result: {text[-1500:]}")
            continue
        total += int(found[1])
        lines = re.findall(r"line \d+: .*(?:engine \[.*model|AccountReportedAlready).*", text)
        refused = [line for line in lines if "AccountReportedAlready" in line]
        other = int(found[3]) - len(refused)
        print(f"{variant} {file} half {part}: {found[0]}; refused {len(refused)}, wrong {other}")
        print(text[:12000] if other else "\n".join(refused[:40]))
        wrong += other
    if total != count:
        fail(f"{file}: {total} of {count} histories ran")
    if faulty is not None and (bool(wrong) if isinstance(faulty, bool) else wrong) != faulty:
        fail(f"{file}: {variant} gave {wrong} other results")
    print(f"{file}: {total} of {count} histories ran")


# Histories without a correction in which the new code counts differently from main, each decided: file, history, totals of main, totals of the new code.
WANTED = {
    ("look9", "0", "[110]", "[210]"),  # The account is back at its first feed, which reports both purchases.
    ("live", "2", "[600]", "[0]"),  # The bank withdrew the purchase under every name.
}


def against_main(halves):
    """Every history up to its first correction gives the same totals on main and on the new code after each step, or is listed."""
    differences = set()
    for file in sorted(os.listdir("kit/hist")):
        histories = [one.split("\n") for one in open(f"kit/hist/{file}").read().split("\n\n") if one.strip()]
        asked = []
        for at, lines in enumerate(histories):
            kept = []
            for step, line in enumerate(lines):
                if line.startswith("correct "):
                    break
                if line.strip() and line[0] not in "=#":
                    kept.append(line)
                    if line.split()[0] in ("sync", "remove", "open", "import"):
                        kept.append(f"? {at}:{step}")
            asked.append("\n".join(kept))
        want = {line[2:] for one in asked for line in one.split("\n") if line.startswith("? ")}
        open("asked.txt", "w").write("\n\n".join(asked) + "\n")
        said = {}
        for variant in ("main", "fin"):
            text = ""
            for half in halves:
                text += run(variant, ["the_engine_counts_what_the_model_counts", "--nocapture"], {"MODEL_PART": half, "MODEL_HISTORIES": "asked.txt"})[1]
            said[variant] = dict(re.findall(r"total (\d+:\d+) (\[.*?\])", text))
            if set(said[variant]) != want:
                print(text[-1500:])
                fail(f"{file}: {variant} said {len(said[variant])} of {len(want)} totals")
        different = [key for key in want if said["main"].get(key) != said["fin"].get(key)]
        print(f"{file}: {len(histories)} histories, {len(want)} totals, different {len(different)}")
        for key in sorted(different, key=lambda key: [int(part) for part in key.split(":")]):
            at, step = key.split(":")
            found = (file.removesuffix(".txt"), at, said["main"].get(key), said["fin"].get(key))
            print(" ", found, "after", histories[int(at)][int(step)], "" if found in WANTED else "NOT LISTED")
            differences.add(found)
    if differences != WANTED:
        fail(f"not listed: {sorted(map(str, differences - WANTED))}; listed but gone: {sorted(map(str, WANTED - differences))}")


def missing_program():
    """The planted fault: a job whose program is missing must end with that message."""
    try:
        red("absent", PENDING)
    except SystemExit as end:
        if str(end) == "NOT PROVEN: the program bin/tb_absent is missing":
            print("the job ends as it must:", end)
            return
    fail("a missing program did not end the job")


def same(first, new_code="fin"):
    seconds, up = "1500", first + 4000
    lines = {}
    for variant in ("main", new_code):
        run(variant, ["--list"], {})
        subprocess.run([sys.executable, "kit/drive.py", f"bin/tb_{variant}", str(first), str(up), seconds], check=True)
        lines[variant] = {line.split(":")[0]: line for line in open(f"bin/tb_{variant}.res{first}")}
    main, new = lines["main"], lines[new_code]
    both = sorted(set(main) & set(new), key=int)
    different = [key for key in both if main[key] != new[key]]
    print(f"histories: main {len(main)}, new {len(new)}, both {len(both)}, different {len(different)}")
    print("one of them:", main[both[0]][:600] if both else None)
    for key in different[:3]:
        print(main[key][:1500], new[key][:1500])
    if different or len(both) < 1000:
        fail("the totals differ, or fewer than 1,000 histories were compared")


def look(variant, filters, env, skip=()):
    """Shows which tests fail with a switch. It proves nothing: `red` does, with the numbers."""
    _, _, said = results(variant, filters, skip, env)
    for name, text in said.items():
        print("  ", name.removeprefix(C), numbers(text), text.split("minimal failing input", 1)[-1][:1500] if "minimal" in text else "")


def cost(size):
    _, text = run("fin", ["measure_corrections", "--ignored", "--nocapture"], {"SIZE": size})
    lines = re.findall(rf"^.* {size}: .*", text, re.M)
    print("\n".join(lines))
    if len(lines) != 3:
        fail(f"3 measurements expected: {text[-2000:]}")


SWITCHES = [{"SHARE": "1"}, {"HOP": "1"}, {"MOVED": "1"}, {"PLACE": "1"}, {"TWO": "1"}, {"PUSHED": "1", "OLD": "1", "MOVED": "1", "TWO": "1", "SHARE": "1"}]
JOBS = {
    "fixed": lambda: (
        green(["storage::sync::tests"], [*LOOK, *RANDOM]),
        [green([group]) for group in ("storage::owner_undo", "storage::undo", "storage::imports", "storage::duplicates", "storage::journal", "storage::sign_in", "storage::accounts", "client", "ops::", "server")],
    ),
    "random-listed": lambda: green([LISTED], env={"PROPTEST_CASES": "600"}),
    "random-among": lambda: green([AMONG], env={"PROPTEST_CASES": "600"}),
    "random-three": lambda: green([THREE, ORDER], env={"PROPTEST_CASES": "600"}),
    "hist-all3": lambda: histories("fin", "all3"),
    "hist-v2": lambda: (histories("fin", "v2p1ok"), histories("fin", "v2p2ok")),
    "hist-part3": lambda: histories("fin", "part3"),
    "hist-part4": lambda: histories("fin", "part4"),
    "hist-part5": lambda: histories("fin", "part5"),
    "hist-part6": lambda: histories("fin", "part6"),
    "hist-part7": lambda: (histories("fin", "part7"), histories("fin", "part7m")),
    "hist-part7-main": lambda: histories("main", "part7m"),
    "red-old-part7": lambda: histories("old", "part7", faulty=True),
    "pr-part7": lambda: (histories("pr", "part7", 19), histories("pr", "part7m")),
    "judge-fin": lambda: [histories("fin", file, faulty=None) for file in ("judge", "short")],
    "judge-main": lambda: [histories("main", file, faulty=None) for file in ("judge", "short_main")],
    "judge-read": lambda: [histories("read", file, faulty=None) for file in ("judge", "short", "part9")],
    "look9-fin": lambda: histories("fin", "look9", faulty=None),
    "look9-main": lambda: histories("main", "look9", faulty=None),
    "live-fin": lambda: histories("fin", "live", faulty=None),
    "live-main": lambda: histories("main", "live", faulty=None),
    "hist-part8": lambda: (histories("fin", "part8"), histories("fin", "part8m")),
    "hist-part9": lambda: histories("fin", "part9"),
    "red-ended": lambda: red_assert(C + "a_replaced_feed_is_listed_as_ended_and_can_join_an_account_the_bank_still_reports", "replaced.ended", {"ENDED": "1"}),
    "red-closed": lambda: red_assert(C + "the_account_of_a_removed_connection_s_feed_is_closed_after_a_correction", "setup.feeds().iter().all(|(closed, ..)| *closed)", {"CLOSED": "1"}),
    "look-reading": lambda: [look("sw", [C + "a_purchase_"], {switch: "1"}) for switch in ("READ", "WORD", "MOVED")],
    "red-word": lambda: red("sw", {C + "a_purchase_the_bank_moved_goes_with_its_later_name_and_not_with_the_account_it_left": ("[1400, 900]", "[500, 900]")}, {"WORD": "1"}),
    "red-below": lambda: red("sw", {C + "a_removed_banks_purchase_stays_when_the_next_bank_moves_replaces_and_withdraws_its_own": ("[0, 0, 0, 0]", "[10000, 0, 0, 0]")}, {"BELOW": "1"}),
    "red-late": lambda: red("sw", {C + "a_purchase_moved_there_and_back_under_a_new_name_counts_once_after_a_correction": ("[10000, 0, 10000]", "[0, 0, 10000]")}, {"LATE": "1"}),
    "red-once": lambda: red("sw", {C + "a_purchase_withdrawn_under_all_its_names_stays_withdrawn_after_a_correction_there_and_back": ("[50000, 0]", "[0, 0]")}, {"ONCE": "1"}),
    "against-main": lambda: against_main(("0", "1")),
    "probe": lambda: subprocess.run([sys.executable, "kit/probe.py", "kit/hist/probe.txt"], check=True),
    "hist-part8-main": lambda: histories("main", "part8m"),
    "look-old-part8": lambda: histories("old", "part8", faulty=None),
    "pr-part8": lambda: (histories("pr", "part8", 16), histories("pr", "part8m")),
    "hist-part6-main": lambda: histories("main", "part6"),
    "cost-1000": lambda: cost("1000"),
    "cost-10000": lambda: cost("10000"),
    "same-0": lambda: same(0),
    "same-1": lambda: same(4000),
    "red-old-fixed": lambda: red("old", PENDING),
    "red-old-listed": lambda: red_random("old", LISTED, {}, r"Pend\("),
    "red-old-among": lambda: red_random("old", AMONG, {}, r"pending: true"),
    "red-old-part4": lambda: histories("old", "part4", faulty=True),
    "red-old-part5": lambda: histories("old", "part5", faulty=True),
    "look-switch-fixed": lambda: (results("sw", [C], [*LOOK, *RANDOM]), [look("sw", [C], env, [*LOOK, *RANDOM]) for env in SWITCHES]),
    "look-switch-random": lambda: [look("sw", [name], {"PROPTEST_CASES": "200", **env}) for name in (AMONG, LISTED) for env in SWITCHES],
    "pr-all3": lambda: histories("pr", "all3", 121),
    "pr-v2": lambda: (histories("pr", "v2p1ok", 51), histories("pr", "v2p2ok", 13)),
    "pr-part3": lambda: histories("pr", "part3", 24),
    "pr-part4": lambda: histories("pr", "part4", 43),
    "pr-part5": lambda: histories("pr", "part5", 32),
    "pr-part6": lambda: histories("pr", "part6"),
    "pr-same": lambda: same(0, "pr"),
    "missing-program": missing_program,
}
JOBS[sys.argv[1]]()
print("NOT PROVEN" if bad else "PROVEN", sys.argv[1])
sys.exit(bool(bad))
