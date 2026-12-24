"""Prints the totals of each program after each step of the histories in a file. It judges nothing."""
import os
import subprocess
import sys

text = open(sys.argv[1]).read()
histories = [[line for line in one.split("\n") if line.strip()] for one in text.replace("\r", "").split("\n\n") if one.strip()]
programs = [("new", "tb_fin", {}), ("before the short rule", "before/tb_fin", {}), ("pull request", "tb_pr", {}), ("main", "tb_main", {})]
programs += [(f"new, {switch} off", "tb_fin", {switch: "1"}) for switch in ("READ", "WORD", "LATE", "BELOW", "MOVED", "ONCE")]
programs = [(name, f"bin/{program}", switches) for name, program, switches in programs if os.path.exists(f"bin/{program}")]
# A total that cannot be ends each history after one more step, so the program says what it counts there.
steps = [(at, step) for at, lines in enumerate(histories) for step, line in enumerate(lines) if line.split()[0] in ("sync", "correct", "remove", "open", "import")]
parts = ["\n".join(line for line in histories[at][: step + 1] if not line.startswith("=")) + "\n= 7" for at, step in steps]
open("probe.txt", "w").write("\n\n".join(parts) + "\n")
said = {}
for name, program, switches in programs:
    os.chmod(program, 0o755)
    for half in (0, 1):
        env = {**os.environ, **switches, "MODEL_HISTORIES": "probe.txt", "MODEL_PART": str(half)}
        done = subprocess.run([program, "the_engine_counts_what_the_model_counts", "--nocapture"], env=env, capture_output=True, text=True, errors="replace")
        lines = [line for line in done.stdout.split("\n") + done.stderr.split("\n") if line.startswith("line ")]
        mine = steps[half::2]
        if len(lines) != len(mine):
            sys.exit(f"{name}: {len(lines)} answers for {len(mine)} steps\n{done.stdout[-1500:]}{done.stderr[-1500:]}")
        for place, line in zip(mine, lines):
            said[name, place] = line.split("engine ")[1].split(", model")[0] if "engine " in line else line.split(": ", 2)[-1][:40]
for at, lines in enumerate(histories):
    print(f"\n{lines[0]}")
    for step, line in enumerate(lines):
        if (at, step) in steps:
            first = said["new", (at, step)]
            others = [f"{name}: {said[name, (at, step)]}" for name, _, _ in programs[1:] if said[name, (at, step)] != first]
            print(f"  {line:<24} new {first:<14} {'; '.join(others)}")
