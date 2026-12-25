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
    C + "a_purchase_sent_as_pending_before_the_other_connection_was_removed_leaves_that_ones_purchase": ("[10000, 0, 10000]", "[10000, 10000, 10000]"),
    C + "a_purchase_that_was_pending_when_its_connection_was_removed_stays_uncounted_after_a_correction": ("[0, 10000, 10000]", "[0, 0, 0]"),
}
# The history in which a new connection changes the amount of a purchase that the removed one also had.
SEED = 1008830
WAIVER = "storage::sync::tests::reachable::two_purchases_of_a_removed_connection_stay_two_when_a_new_connection_moves_one"
# Every random history that was once red because the check knew too little: two shapes, both the same on main.
SEEDS = (SEED, 1701807, 1512686, 2102729, 2102682, 3007287, 3006358, 4000811, 4642667, 4739652, 5001124)
RED_TWICE = ('Some((5, "account 1 counts 2 of 510, the messages allow 1 to 1", false))', "None")
CHANGED = "storage::sync::tests::reachable::a_changed_purchase_counts_beside_the_other_one_of_a_removed_connection_that_it_now_equals"
BOTH = "storage::sync::tests::reachable::a_changed_purchase_that_equals_another_one_its_connection_reports_makes_two"
RED_THIRD = {
    CHANGED: ('(0, Some((5, "account 2 counts 3 of 600, the messages allow 1 to 2", false)))', "(0, None)"),
    BOTH: ('Some((5, "account 1 counts 4 of 600, the messages allow 2 to 2", false))', "None"),
}
ONCE = "storage::sync::tests::reachable::a_purchase_whose_amount_a_new_connection_changed_counts_once"
RETURNED = "storage::sync::tests::reachable::an_equal_purchase_that_a_new_connection_moves_after_the_other_one_counts_beside_it"
RED_STAYS = ('Some((7, "account 2 counts 2 of 500, the messages allow 1 to 1; accounts 1 and 2 count 3 of 500 together, the messages allow 2", false))', "None")
RED_MORE = ('Some((7, "account 2 counts 3 of 500, the messages allow 1 to 2; accounts 1 and 2 count 3 of 500 together, the messages allow 2", false))', "None")
REFUSED = "called `Result::unwrap_err()` on an `Ok` value"
# What each rule of the correction is for: the fixed tests that fail without it, with the numbers they fail with, or the text.
RULES = {
    "holder": {
        C + "a_purchase_the_bank_moved_to_a_corrected_account_moves_with_it": ("[0, 10000, 10000]", "[0, 0, 20000]"),
        C + "a_correction_beside_a_chain_of_moved_purchases_loses_none": ("[10000, 0, 10000, 10000]", "[20000, 0, 0, 10000]"),
    },
    "removed": {
        C + "a_purchase_withdrawn_by_the_connection_that_stays_does_not_come_back": ("499550", "500000"),
        C + "a_removed_feed_with_only_a_withdrawn_purchase_moves_and_moves_back": ("0", "450"),
        C + "a_link_that_only_moved_to_another_copy_is_not_taken_for_a_withdrawn_one": ("450", "900"),
    },
    "refusal": {
        C + "two_accounts_a_removed_connection_listed_never_become_one_and_the_refusal_changes_nothing": REFUSED,
        C + "a_statement_of_one_of_two_accounts_listed_side_by_side_is_kept_when_joining_them_is_refused": REFUSED,
    },
    "closed": {
        C + "the_account_of_a_removed_connection_s_feed_is_closed_after_a_correction": "assertion failed: setup.feeds().iter().all(|(closed, ..)| *closed)",
    },
    "chain": {
        C + "accounts_linked_by_two_moved_purchases_keep_their_totals_after_a_correction": ("[10700, 0, 300, 50]", "[10700, 0, 350, 0]"),
        C + "a_purchase_the_bank_moved_to_a_wrongly_continued_account_leaves_the_removed_banks_purchase": ("[0, 0, 10000]", "[10000, 0, 10000]"),
    },
    "live": {
        C + "a_statement_made_while_another_connection_was_still_there_leaves_that_ones_purchase": ("[10000, 0, 10000]", "[10000, 10000, 10000]"),
        C + "two_connections_removed_in_one_minute_keep_what_each_said_last": ("[10900, 900, 10900]", "[10900, 10900, 10900]"),
    },
}
bad = []


def fail(why):
    bad.append(why)
    print("NOT PROVEN:", why)


def run(variant, args, env):
    """The output of the variant's tests. A missing program ends the job."""
    # `old` is the code before the correction said a pending statement again; `long` has the rules for replaced accounts still in it.
    program = f"bin/tb_{'long' if variant == 'old' else variant}"
    env = {**env, "PENDING": "old"} if variant == "old" else env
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


def every_order(test, cases, limit=9000):
    """The property test of every operation in every order, with corrections among the steps. A failure prints its shortest steps in full."""
    code, text = run("fin", ["storage::imports::tests::" + test, "--exact", "--nocapture"], {"PROPTEST_CASES": str(cases)})
    met = re.findall(r"^CORRECTION (\S+) feeds (\d+) newest (\S+) live (\S+)", text, re.M)
    print(f"{len(met)} corrections:", {" ".join(key): met.count(key) for key in sorted(set(met))})
    print("a category was kept by a purchase that never stopped counting:", len(set(re.findall(r"CORRECTION .*\nKEPT", text))), "kinds,", len(re.findall(r"^CORRECTION .*\nKEPT", text, re.M)), "corrections")
    print("\n".join(line for line in text.split("\n") if not line.startswith(("CORRECTION ", "KEPT ")))[-limit:])
    if code or "1 passed" not in text:
        fail(f"{test}: exit {code}")


def replaced():
    """Four histories with the rows after each step, without judging: an identifier replaced on a live connection, and the same with a new connection."""
    for variant, file in (("main", "replaced_main"), ("fin", "replaced"), ("long", "replaced")):
        for part in "01":
            _, text = run(variant, ["the_engine_counts_what_the_model_counts", "--nocapture"], {"MODEL_PART": part, "MODEL_HISTORIES": f"kit/{file}.txt", "MODEL_STEPS": "1"})
            print(f"== {variant} half {part}", text[:9000], sep="\n")
            if "histories 2," not in text:
                fail(f"{variant} half {part}: two histories did not run")


def rows():
    """One order of steps, with and without the exclusion and the corrections, with every purchase and its category after each step. It only prints."""
    for variant in ("main", "fin"):
        _, text = run(variant, ["one_order_prints_its_rows", "--nocapture"], {"ORDER_ROWS": "1"})
        print(f"== {variant}", text, sep="\n")
        if "ORDERS red" not in text:
            fail(f"{variant}: the orders did not run")


def twins():
    """An account that two connections were joined to, in every form of the first one's end and of the other one's withdrawal, with the totals worked out by hand."""
    for part in "01":
        _, text = run("fin", ["the_engine_counts_what_the_model_counts", "--nocapture"], {"MODEL_PART": part, "MODEL_HISTORIES": "kit/twins.txt"})
        print(f"== half {part}", text, sep="\n")
        if "histories 24," not in text:
            fail(f"half {part}: 24 histories did not run")


FIXED = C + "a_purchase_a_file_still_reports_keeps_its_category_through_a_change_and_the_change_back"


def fixed_category():
    """The one history that was red passes, and each planted fault turns it red: no category, the wrong purchase, another setter."""
    _, done, _ = results("fin", [FIXED], more=["--exact"])
    print("fin", done)
    if done.get(FIXED) != "ok":
        fail("the fixed test should pass")
    for variant in ("category", "wrong", "setter"):
        _, done, said = results(variant, [FIXED], more=["--exact"])
        print(variant, done.get(FIXED), said.get(FIXED, "")[:1200])
        if done.get(FIXED) != "FAILED":
            fail(f"{variant}: the fixed test does not notice it")


def survivors():
    """Each change that the mutation job made and no test noticed turns its new test red."""
    tests = {
        "place": C + "a_category_set_after_a_correction_comes_along_with_the_change_back",
        "third-account": C + "the_answer_names_a_third_account_that_reported_the_purchase_with_another_amount",
    }
    green([C])
    for variant, test in tests.items():
        _, done, said = results(variant, [test], more=["--exact"])
        print(variant, done.get(test), said.get(test, "")[:900])
        if done.get(test) != "FAILED":
            fail(f"{variant}: the new test does not notice it")


def category():
    """A planted fault: a correction that carries no category along must turn the property tests of every order red at the check of the categories."""
    for test in ("syncs_removals_imports_and_exclusions_in_every_order_count_each_purchase_once", "feeds_and_exclusions_over_equal_purchases_in_every_order_count_each_purchase_once"):
        code, text = run("category", ["storage::imports::tests::" + test, "--exact", "--nocapture"], {"PROPTEST_CASES": "10000", "PROPTEST_MAX_SHRINK_ITERS": "300"})
        said = [line for line in text.split("\n") if re.search(r"minimal failing|Test failed|successes|test result", line)]
        print(f"== {test[:20]}: exit {code}", *(line[:900] for line in said[:4]), sep="\n  ", flush=True)
        if "started being counted with no category" not in text:
            fail(f"{test} does not notice a lost category")


def bites():
    """What the property test of every order says when the correction misses one of its rules. Only printed: a rule can need a history this test does not make."""
    tests = ("syncs_removals_imports_and_exclusions_in_every_order_count_each_purchase_once", "feeds_and_exclusions_over_equal_purchases_in_every_order_count_each_purchase_once")
    for name in ("holder", "removed", "refusal", "closed", "chain", "live", "now"):
        for test in tests:
            code, text = run(name, ["storage::imports::tests::" + test, "--exact", "--nocapture"], {"PROPTEST_CASES": "3000", "PROPTEST_MAX_SHRINK_ITERS": "300"})
            said = [line for line in text.split("\n") if re.search(r"minimal failing|Test failed|successes|test result", line)]
            print(f"== without {name}, {test[:20]}: exit {code}", *(line[:900] for line in said[:4]), sep="\n  ", flush=True)


def numbers(text):
    found = re.search(r"left: (.*)\n\s*right: (.*)", text)
    return found.groups() if found else (None, None)


def red(variant, expected, env=None):
    for name, wanted in expected.items():
        _, done, said = results(variant, [name], env=env, more=["--exact"])
        got = numbers(said.get(name, ""))
        print("  ", name.removeprefix(C), done.get(name), got)
        seen = wanted in said.get(name, "") if isinstance(wanted, str) else got == wanted
        if done.get(name) != "FAILED" or not seen:
            fail(f"{variant}: {name} should fail with {wanted}")


def rule(name):
    """The rule is needed: its tests fail without it. The random histories show how often a reachable one needs it; their number is only printed."""
    red(name, RULES[name])
    done = subprocess.run([sys.executable, "kit/reach.py", "900", "100000", "fin=fin", f"{name}={name}"], env={**os.environ, "FIRST": "6000000"})
    judged(done.returncode, differences=True)


def played():
    """The fixed histories of every shape the check allows, with exact totals: without a correction on main and on the new code, with one on the new code."""
    for variant in ("main", "fin"):
        histories(variant, "limits")
    for file in ("limits_corrected", "unchanged"):
        histories("fin", file)


def seeds():
    """Every random history that was once red: right now, the same with the long form, and the same on main without its corrections."""
    for seed in SEEDS:
        reach(seed, 300, "fin=fin", "long=long", seeds=1)
        reach(seed, 300, "no-main=main:REACH_UNCORRECTED", "no-fin=fin:REACH_UNCORRECTED", seeds=1)


def model():
    """Random histories of the model that session 375 wrote on its own, with its totals, played on the new code."""
    where = {"FOLLOW": "1", "SWAP": "3", "ALL": "1", "PENDING": "0", "CHANGE": "1", "REFUSE": "2", "RETURN": "1", "MAXREP": "0", "ONCE": "0", "WORD1": "0", "OWNEND": "0", "COUNT": "1"}
    os.chmod("bin/tb_fin", 0o755)
    done = subprocess.run([sys.executable, "real.py", os.path.abspath("bin/tb_fin"), "9471", "5400", "12"], cwd="kit/model", env={**os.environ, **where})
    if done.returncode:
        fail("the model and the new code differ")


MODEL = {"FOLLOW": "1", "SWAP": "3", "ALL": "1", "PENDING": "0", "CHANGE": "1", "REFUSE": "2", "RETURN": "1", "MAXREP": "0", "ONCE": "0", "WORD1": "0", "OWNEND": "0", "COUNT": "1"}


def model_lists(variant, path, env=None):
    """How many histories ran and differ, with the first different line of each: the totals of the program and those of the file."""
    ran = different = 0
    firsts, whole = [], ""
    for part in "01":
        _, text = run(variant, ["the_engine_counts_what_the_model_counts", "--nocapture"], {"MODEL_PART": part, "MODEL_HISTORIES": path, **(env or {})})
        found = re.search(r"histories (\d+), totals compared (\d+), different (\d+)", text)
        if not found:
            fail(f"{variant} {path}: no result")
        ran, different, whole = ran + int(found[1]), different + int(found[3]), whole + text
        firsts += [[[int(n) for n in side.split(",")] for side in pair] for pair in re.findall(r"line \d+: engine \[([-\d, ]+)\], model \[([-\d, ]+)\]", text)]
    return ran, different, firsts, whole


def model_last():
    """The three histories whose last account the model did not list, with the right list and with the old one, then new random ones with the corrected model."""
    ran, different, _, whole = model_lists("fin", "kit/last-account.txt", {"MODEL_STEPS": "1"})
    print(whole[:12000])
    print(f"fin, the right lists: histories {ran}, different {different}")
    if ran != 3 or different:
        fail("one of the three histories is still different")
    text = open("kit/last-account.txt").read()
    open("old-lists.txt", "w").write(re.sub(r"(?m)^(= (?:\d+ ){4})0$", lambda m: m[1].rstrip(), text))
    ran, different, firsts, _ = model_lists("fin", "old-lists.txt")
    print(f"fin, the old lists without the last account: histories {ran}, different {different}", firsts)
    if different != 3:
        fail("a missing empty account at the end must stay a difference")
    done = subprocess.run([sys.executable, "real.py", os.path.abspath("bin/tb_fin"), "9533", "1500", "12"], cwd="kit/model", env={**os.environ, **MODEL})
    if done.returncode:
        fail("the model and the new code differ")


def red_last(variant):
    """A purchase lost from, or added to, the newest account: the random histories must show it there."""
    subprocess.run([sys.executable, "gen11.py", "777", "last.txt", "3000", "300", "12"], cwd="kit/model", env={**os.environ, **MODEL}, check=True)
    ran, different, firsts, _ = model_lists("fin", "kit/model/last.txt")
    print(f"fin: histories {ran}, different {different}")
    if different or ran < 2000:
        fail("the real code must be right on these histories")
    ran, different, firsts, _ = model_lists(variant, "kit/model/last.txt")
    less = [pair for pair in firsts if len(pair[0]) == len(pair[1]) > 1 and pair[0][:-1] == pair[1][:-1] and pair[0][-1] != pair[1][-1]]
    print(f"{variant}: histories {ran}, different {different}, first difference only in the last one of several accounts {len(less)}", less[:5])
    if len(less) < 100:
        fail("the fault in the last account was not seen there")


def red_random(variant, name, env, word):
    """The random test must fail on a total, with a history that holds `word`."""
    _, done, said = results(variant, [name], env={"PROPTEST_CASES": "600", **env}, more=["--exact"])
    text = said.get(name, "")
    print(text[-3500:])
    smallest = text.split("minimal failing input", 1)[-1]
    if done.get(name) != "FAILED" or "minimal failing input" not in text or None in numbers(text) or not re.search(word, smallest):
        fail(f"{variant}: {name} should find a wrong total in a history with {word}")


def cut(history):
    """The history up to the first thing the product cannot do before #375: another bank account for a stored account whose own one belongs to a connection that is not removed. And whether something was cut off."""
    gone, row, accounts, kept = set(), {}, 0, []
    for line in history.strip("\n").split("\n"):
        word = line.split()
        if word and word[0] == "remove":
            gone.add(word[1])
        elif word and word[0] == "new":
            row[str(accounts)] = (word[1], word[2])
            accounts += 1
        elif word and word[0] == "open":
            now = row.get(word[1])
            if now and now[0] not in gone and now != (word[2], word[3]):
                return kept, True
            row[word[1]] = (word[2], word[3])
        elif word and word[0] == "correct":
            feed, to = (word[1], word[2]), word[4]
            if to == "new":
                to = str(accounts)
                accounts += 1
            if row.get(word[3]) == feed:
                row[word[3]] = None
            now = row.get(to)
            if now is None or now[0] in gone:
                row[to] = feed
        kept.append(line)
    return kept, False


def possible(file):
    """The histories of the file, each up to the first thing the product cannot do yet, and how many were cut."""
    read = [cut(one) for one in open(f"kit/hist/{file}.txt").read().split("\n\n") if one.strip()]
    print(f"{file}: {len(read)} histories, {sum(short for _, short in read)} cut before a live bank account is replaced, {sum(any(line.startswith('correct ') for line in kept) for kept, _ in read)} with a correction")
    return [kept for kept, _ in read]


def histories(variant, file, faulty=False):
    """Every history of the file must run. The new code may give no other total, and the `faulty` old code must give one, or exactly the number that `faulty` is; None only counts."""
    played = possible(file)
    path, count = f"{file}.cut.txt", len(played)
    open(path, "w").write("\n\n".join("\n".join(kept) for kept in played) + "\n")
    total = wrong = 0
    for part in ("0", "1"):
        _, text = run(variant, ["the_engine_counts_what_the_model_counts", "--nocapture"], {"MODEL_PART": part, "MODEL_HISTORIES": path, **({} if file in ("limits", "limits_corrected", "unchanged") else {"MODEL_ALIAS": "1"})})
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
    return wrong


def removed_then(at):
    """The histories session 375 aimed at the question whether another connection was removed at that time: no wrong total, and none that differs from main without a correction. `now` asks whether it is removed now, and must be wrong in each file."""
    file = sorted(one.removesuffix(".txt") for one in os.listdir("kit/hist") if one.startswith("then"))[at]
    histories("fin", file)
    against_main(("0", "1"), [f"{file}.txt"])
    count, right, before, found = 0, 0, 0, []
    for part in "01":
        _, text = run("now", ["the_engine_counts_what_the_model_counts", "--nocapture"], {"MODEL_PART": part, "MODEL_HISTORIES": f"kit/hist/{file}.txt", "MODEL_ALIAS": "1"})
        said = re.search(r"histories (\d+), totals compared (\d+), different (\d+)", text)
        if not said:
            fail(f"{file}: the program with the planted fault said no result")
        wrong = re.findall(r"line (\d+): engine \[(.*?)\], model \[(.*?)\], after (\d+) right totals\n((?:(?!line \d+: engine).+\n)+)", text)
        if len(wrong) != int(said[3]):
            fail(f"{file}: {said[3]} histories differ, and {len(wrong)} of them say where")
        count, right, found = count + int(said[1]), right + int(said[2]), found + wrong
    # The fault is in the correction alone: every total before the first correction that goes wrong is right, and the first wrong one stands right behind a correction.
    behind = lower = higher = 0
    for at, engine, model, after, history in found:
        before += int(after)
        lines = history.split("\n")
        behind += lines[int(at) - 1].startswith("correct ")
        change = sum(map(int, engine.split(", "))) - sum(map(int, model.split(", ")))
        lower += change < 0
        higher += change > 0
    print(f"FAULT {file}: {count} histories; {len(found)} wrong with the fault, {before} right totals before their first wrong one; {right} totals in the {count - len(found)} others; first wrong total right behind a correction {behind}, sum too low {lower}, too high {higher}")
    if not found or behind != len(found):
        fail(f"{file}: the planted fault is not seen, or something else went wrong before it")


def short():
    """Each red seed as short as it can be made: without its corrections on main and on the new code, and whole on the new code."""
    seeds = "5001124 4000811 4642667 4739652"
    texts = []
    for variant, env in (("main", {"REACH_UNCORRECTED": "1"}), ("fin", {"REACH_UNCORRECTED": "1"}), ("fin", {})):
        code, text = run(variant, ["reachable_shorter", "--nocapture"], {"REACH_SHORTEN": seeds, **env})
        lines = [line for line in text.split("\n") if "SHORT " in line]
        print(f"== {variant} {env}", *lines, sep="\n")
        if code or sum(": wrong " in line for line in lines) != len(seeds.split()):
            fail(f"short on {variant}: no result")
        texts.append(lines)
    if texts[0] != texts[1]:
        fail("main and the new code differ")


def comeback():
    """What session 375 asked for: three files without a correction on both programs, and one correction the new code must refuse."""
    wrong = False
    for variant in ("main", "fin"):
        for file, count in (("exclude", 2), ("withdrawal", 3), ("again", 3), ("comeback", 5), ("comeback2", 10)):
            ran = totals = different = 0
            for part in "01":
                _, text = run(variant, ["the_engine_counts_what_the_model_counts", "--nocapture"], {"MODEL_PART": part, "MODEL_HISTORIES": f"kit/{file}.txt", **({"MODEL_STEPS": "1"} if file in ("again", "exclude", "withdrawal") else {})})
                found = re.search(r"histories (\d+), totals compared (\d+), different (\d+)", text)
                if not found:
                    fail(f"{variant} {file}: no result")
                ran, totals, different = ran + int(found[1]), totals + int(found[2]), different + int(found[3])
                if int(found[3]) or file in ("exclude", "withdrawal"):
                    print(text[:20000])
            print(f"{variant} {file}: histories {ran}, totals compared {totals}, different {different}")
            if ran != count:
                fail(f"{variant} {file}: {ran} of {count} histories ran")
            wrong |= different > 0
    _, text = run("fin", ["the_engine_counts_what_the_model_counts", "--nocapture"], {"MODEL_PART": "0", "MODEL_HISTORIES": "kit/refused-no-name.txt"})
    refused = [line for line in text.split("\n") if "correct 3 Q3 2 0: AccountOfAnotherBank" in line]
    print("refused-no-name:", *refused or [text[:3000]], sep="\n")
    if not refused or wrong:
        fail("a total is different, or the correction was not refused")


def look():
    """The shortened red seed, its two neighbours and the histories session 375 asked for: the rows written in the file, on main and on the new code."""
    for variant in ("main", "fin"):
        for part, count in (("0", 4), ("1", 4)):
            _, text = run(variant, ["the_engine_counts_what_the_model_counts", "--nocapture"], {"MODEL_PART": part, "MODEL_HISTORIES": "kit/look.txt", "MODEL_ALIAS": "1", "MODEL_STEPS": "1"})
            print(f"== {variant} half {part}", text[:9000], sep="\n")
            found = re.search(r"histories (\d+), totals compared (\d+), different (\d+)", text)
            if not found or (int(found[1]), int(found[3])) != (count, 0):
                fail(f"look on {variant}, half {part}: {found and found[0]}")


def against_main(halves, files=None):
    """Every history up to its first correction gives the same totals on main and on the new code after each step."""
    differences = set()
    for file in files or sorted(os.listdir("kit/hist")):
        histories = possible(file.removesuffix(".txt"))
        asked = []
        for at, lines in enumerate(histories):
            kept = []
            for step, line in enumerate(lines):
                if line.startswith("correct "):
                    break
                if line.strip() and line[0] not in "=#?":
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
            print(" ", found, "after", histories[int(at)][int(step)])
            differences.add(found)
    if differences:
        fail(f"{len(differences)} totals differ from main")


def judged(code, differences=False):
    """Says which of the three went wrong in a random run: a total, a program without a result, or the script."""
    if code & 4 and not differences:
        fail("a total is wrong or different")
    if code & 8:
        fail("no result: a program did not start or stopped early")
    if code & ~12:
        fail(f"no result: the script ended with {code}")


def reach(first, seconds, *runs, seeds=100000):
    """Random histories the product can make: no wrong total, and the same totals in every program."""
    done = subprocess.run([sys.executable, "kit/reach.py", str(seconds), str(seeds), *runs], env={**os.environ, "FIRST": str(first)})
    judged(done.returncode)


def five_on_main():
    """The five histories count the same on main: no correction is in them."""
    code, done, said = results("main", [CHANGED, BOTH])
    if code or said or len(done) != 2:
        fail(f"main: {len(done)} ran, {sorted(said)}")


def twice():
    """The planted fault: the removed connection's purchase stays beside the changed one. The check must see the purchase that counts twice."""
    out = "twice.txt"
    run("twice", ["reachable_trace"], {"REACH_OUT": out, "REACH_FROM": str(SEED), "REACH_TO": str(SEED + 1)})
    text = open(out).read()
    print(text)
    if "WRONG act 15 corrected false: account 2 counts 2 of 510, the messages allow 1 to 1\t" not in text or "(2, 500), (2, 510), (2, 510)" not in text:
        fail("the purchase that counts with both its amounts was not seen")
    red("twice", {ONCE: RED_TWICE})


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


def cost(size):
    _, text = run("fin", ["measure_corrections", "--ignored", "--nocapture"], {"SIZE": size})
    lines = re.findall(rf"^.* {size}: .*", text, re.M)
    print("\n".join(lines))
    if len(lines) != 3:
        fail(f"3 measurements expected: {text[-2000:]}")


JOBS = {
    "bites": bites,
    "replaced": replaced,
    "rows": rows,
    "category": category,
    "survivors": survivors,
    "fixed-category": fixed_category,
    "twins": twins,
    **{f"order-{at}": lambda: every_order("syncs_removals_imports_and_exclusions_in_every_order_count_each_purchase_once", 10000) for at in range(4)},
    **{f"equal-{at}": lambda: every_order("feeds_and_exclusions_over_equal_purchases_in_every_order_count_each_purchase_once", 10000) for at in (0, 1)},
    "fixed": lambda: (
        green(["storage::sync::tests"], [*LOOK, *RANDOM]),
        [green([group]) for group in ("storage::owner_undo", "storage::undo", "storage::imports", "storage::duplicates", "storage::journal", "storage::sign_in", "storage::accounts", "client", "ops::", "server")],
    ),
    "random-listed": lambda: green([LISTED], env={"PROPTEST_CASES": "600"}),
    "random-among": lambda: green([AMONG], env={"PROPTEST_CASES": "600"}),
    "random-three": lambda: green([THREE, ORDER], env={"PROPTEST_CASES": "600"}),
    "hist-old": lambda: [histories("fin", file) for file in ("all3", "v2p1ok", "v2p2ok", "part3", "part9")],
    "hist-new": lambda: [histories("fin", file) for file in ("part4", "part5", "part6", "part7", "part7m", "part8", "part8m")],
    "hist-judge": lambda: [histories("fin", file, faulty=None) for file in ("judge", "short", "look9", "live")],
    "main-pairs": lambda: [histories("main", file) for file in ("part6", "part7m", "part8m")],
    "against-main": lambda: against_main(("0", "1")),
    "cost-1000": lambda: cost("1000"),
    "cost-10000": lambda: cost("10000"),
    "same-0": lambda: same(0),
    "same-1": lambda: same(4000),
    "red-old-fixed": lambda: red("old", PENDING),
    "red-old-listed": lambda: red_random("old", LISTED, {}, r"Pend\("),
    "red-old-among": lambda: red_random("old", AMONG, {}, r"pending: true"),
    "red-old-hist": lambda: [histories("old", file, faulty=True) for file in ("part4", "part5")],
    "red-pr": lambda: [histories("pr", file, faulty=True) for file in ("all3", "v2p1ok", "v2p2ok", "part3", "part4", "part5", "part7", "part8")],
    **{f"reach-{at}": lambda at=at: reach(at * 100000, 3000, "fin=fin", "long=long") for at in range(40, 48)},
    **{f"reach-main-{at}": lambda at=at: reach(at * 100000, 2400, "no-main=main:REACH_UNCORRECTED", "no-fin=fin:REACH_UNCORRECTED") for at in (50, 51)},
    "seeds": seeds,
    "limits": played,
    "model": model,
    **{f"rule-{name}": lambda name=name: rule(name) for name in RULES},
    **{f"then-{at}": lambda at=at: removed_then(at) for at in range(6)},
    "look": look,
    "comeback": comeback,
    "short": short,
    "red-now-waiver": lambda: [red("now", RULES["live"]), green([WAIVER]), red("waived", {WAIVER: "right: [(2, 500), (2, 500)]"})],
    "five": lambda: (green([CHANGED, BOTH, ONCE, RETURNED]), five_on_main()),
    "red-third": lambda: red("third", RED_THIRD),
    "red-twice": twice,
    "red-stays": lambda: red("stays", {RETURNED: RED_STAYS}),
    "red-more": lambda: red("more", {RETURNED: RED_MORE}),
    "missing-program": missing_program,
    "model-last": model_last,
    "red-lose-last": lambda: red_last("lose-last"),
    "red-add-last": lambda: red_last("add-last"),
}
JOBS[sys.argv[1]]()
print("NOT PROVEN" if bad else "PROVEN", sys.argv[1])
sys.exit(bool(bad))
