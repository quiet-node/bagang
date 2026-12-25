"""Runs the histories the product can make, with the code of this branch, with one of its pieces left out, or with main.

reach.py <seconds> <seeds> <name=program[:SWITCH...]> ...: runs the same seeds in each program and compares each with the first."""
import collections, os, re, subprocess, sys, time

seconds, seeds = float(sys.argv[1]), int(sys.argv[2])
first = int(os.environ.get("FIRST", "0"))
runs = {}
for spec in sys.argv[3:]:
    name, _, rest = spec.partition("=")
    program, *switches = rest.split(":")
    out = f"/tmp/{name}.txt"
    env = {**os.environ, "REACH_OUT": out, "REACH_FROM": str(first), "REACH_TO": str(first + seeds), **{one: "1" for one in switches}}
    runs[name] = (out, subprocess.Popen([os.path.abspath(f"bin/tb_{program}"), "reachable_trace"], env=env, stdout=open(out + ".log", "w"), stderr=subprocess.STDOUT))
end = time.time() + seconds
lines, bad, silent = {}, [], []
for name, (out, process) in runs.items():
    try:
        code = process.wait(max(1, end - time.time()))
    except subprocess.TimeoutExpired:
        process.kill()
        code = "stopped at the time limit"
    text = open(out).read() if os.path.exists(out) else ""
    lines[name] = {one.split(":")[0]: one for one in text.split("\n")[:-1]}
    wrong = [one for one in lines[name].values() if " WRONG " in one]
    kinds = collections.Counter(re.search(r"corrected (true|false)", one)[1] for one in wrong)
    print(f"== {name}: end {code}, {len(lines[name])} histories, {len(wrong)} wrong {dict(kinds)}")
    if wrong:
        bad.append(name)
    if not lines[name] or code not in (0, "stopped at the time limit"):
        silent.append(name)
    if code != 0:
        print(open(out + ".log").read()[-1200:])
    for one in sorted(wrong, key=lambda one: one.count(" [("))[:3]:
        print("  ", one[:2500])
    for what in ("changed", "returned"):
        beside = [one for one in lines[name].values() if f" BESIDE-{what}" in one[-40:]]
        print(f"   {len(beside)} histories where a {what} purchase counts beside a removed connection's: {10000 * len(beside) / max(1, len(lines[name])):.1f} in 10,000")
        for one in sorted(beside, key=len)[:3]:
            print("  ", one[:2500])
    if os.path.exists(out + ".counts") and name == next(iter(runs)):
        print(open(out + ".counts").read())
names = list(runs)
for name in names[1:]:
    one, other = lines[names[0]], lines[name]
    both = sorted(set(one) & set(other), key=int)
    different = [key for key in both if one[key].split(" WRONG ")[0].split("\t")[0] != other[key].split(" WRONG ")[0].split("\t")[0]]
    print(f"== {names[0]} against {name}: {len(both)} histories in both, {len(different)} different")
    if different:
        bad.append(f"{names[0]} against {name}")
    if not both:
        silent.append(f"{names[0]} against {name}")
    for key in sorted(different, key=lambda key: len(one[key]))[:2]:
        print("  ", one[key][:1800])
        print("  ", other[key][:1800])
print("wrong or different:", bad)
print("without a result:", silent)
# Any other exit code but 0 means that this script itself broke.
sys.exit(4 * bool(bad) + 8 * bool(silent))
