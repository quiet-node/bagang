"""Types the commands of owner-trial.md, word for word, into two zsh windows, as the owner does (#195).

Usage: trial.py <program> <fixtures folder>. The program stands where step 2 would build it. Only settings.json gets one more line, which names the made-up Plaid.
"""
import datetime
import fcntl
import os
import pty
import re
import select
import struct
import subprocess
import sys
import tempfile
import termios
import time
import urllib.error
import urllib.request
from pathlib import Path

HERE = Path(__file__).resolve().parent
HOME = Path.home()
SECRET = "made-up-plaid-secret"
steps = {}
number = None
for line in (HERE / "owner-trial.md").read_text().splitlines():
    if found := re.match(r"(\d+)\. ", line):
        number = int(found[1])
    elif number and line.startswith("   ") and not line.strip().startswith(("```", "You see")):
        steps.setdefault(number, line.strip())

faults = []


def clock(text):
    print(f"TIME {datetime.datetime.now().isoformat(timespec='milliseconds')} {text}", flush=True)


def fail(text):
    """Writes a wrong answer down and goes on, so one run shows every fault."""
    faults.append(text)
    print(f"PRACTICE FAIL {text}", flush=True)


class Window:
    """One terminal window with the Mac's own shell."""

    def __init__(self, name):
        self.name = name
        self.shown = ""
        child, self.terminal = pty.fork()
        if child == 0:
            os.environ.update(PS1="@@%?@@ ", TERM="xterm-256color")
            os.execvp("zsh", ["zsh", "-f", "-i"])
        # Wide enough that no line of the screen wraps.
        fcntl.ioctl(self.terminal, termios.TIOCSWINSZ, struct.pack("HHHH", 50, 2000, 0, 0))
        self.wait_for(r"@@0@@ $", 20)

    def wait_for(self, pattern, seconds):
        """Reads until the text since the last command matches."""
        end = time.time() + seconds
        text = ""
        while time.time() < end:
            if select.select([self.terminal], [], [], 0.2)[0]:
                try:
                    text += os.read(self.terminal, 65536).decode(errors="replace")
                except OSError:
                    break
            elif found := re.search(pattern, re.sub(r"\x1b(?:\[[0-9;?]*[A-Za-z]|[=>])", "", text)):
                self.shown += text
                return found
        sys.exit(f"PRACTICE FAIL window {self.name}: no {pattern!r} in:\n{text}")

    def type(self, text):
        os.write(self.terminal, (text + "\r").encode())

    def run(self, step, expected, seconds=60, answers=()):
        """Types the command of a step and wants its text on the screen and the status 0."""
        print(f"step {step}: {steps[step]}", flush=True)
        self.type(steps[step])
        before = len(self.shown)
        for prompt, answer in answers:
            # An answer goes in once its question is on the screen and the program is silent, as a person would do it.
            self.wait_for(prompt, seconds)
            time.sleep(1)
            self.type(answer)
            clock(f"step {step}: answered {prompt!r}")
        found = self.wait_for(r"(?s)(.*)@@(\d+)@@ $", seconds)
        clock(f"step {step}: ended")
        if found[2] != "0" or not re.search(expected, found[1]):
            fail(f"step {step}: status {found[2]}, wanted {expected!r} in:\n{found[1]}")
        else:
            print(f"PRACTICE OK   step {step}", flush=True)
        return self.shown[before:]


program = HOME / "bagang-trial/target/debug/bagang"
program.parent.mkdir(parents=True)
program.write_bytes(Path(sys.argv[1]).read_bytes())
program.chmod(0o755)
work = Path(tempfile.mkdtemp())
(work / "scene").write_text("trial")
clock("made-up Plaid started")
plaid = subprocess.Popen([sys.executable, "-I", str(HERE / "stand_in.py"), sys.argv[2], str(work / "scene"), str(work / "calls.log")])
for _ in range(60):
    try:
        urllib.request.urlopen("http://127.0.0.1:9000/", timeout=1)
    except urllib.error.HTTPError:
        # Any answer will do: it knows no page at this address.
        break
    except OSError:
        time.sleep(0.5)
else:
    sys.exit("PRACTICE FAIL the made-up Plaid does not answer")
clock("made-up Plaid gave its first answer")

server = Window("1")
server.run(3, "")
settings = HOME / "bagang-trial-data/settings.json"
settings.write_text(settings.read_text().replace("}", ', "plaid_stand_in": "127.0.0.1:9000"}'))
print(f"step 4: {steps[4]}", flush=True)
server.type(steps[4])
server.wait_for(r"listening on 127\.0\.0\.1:12509", 60)
print("PRACTICE OK   step 4", flush=True)

window = Window("2")
window.run(5, "")
clock("bank keys called")
window.run(6, '"environment":"sandbox"', answers=(("production: $", "sandbox"), ("client_id: $", "made-up-client-id"), ("secret: $", SECRET)))
window.run(7, r'(?s)https://.*"connection":1')
window.run(8, r'"connection":2')
for _ in range(20):
    time.sleep(6)
    window.type(steps[9])
    status = window.wait_for(r"(?s)(.*)@@0@@ $", 30)[1]
    if status.count('"last_ok_at":"') == 4 and '"initial_import_running":true' not in status:
        break
else:
    fail(f"step 9: {status}")
if status.count('"error":null') < 4:
    fail(f"step 9, an error is shown: {status}")
print(f"step 9: {steps[9]}", flush=True)
key = re.search(r'"key":"([^"]+)"', window.run(10, '"key":"bagang_readonly_'))[1]
print(f"::add-mask::{key}", flush=True)
print(f"step 11: {steps[11]}", flush=True)
screen = window.run(11, "", answers=(("BAGANG_API_KEY\\s*$", key),))
if key in screen:
    fail("step 11: the key is on the screen")
window.run(12, '"amount":7210')
window.run(13, '"state":"finished"')
if window.run(14, '"removed":true').count('"removed":true') != 2:
    fail("step 14: not both removed")
window.run(12, r'(?s)"amount":7210.*"amount":7210')
if SECRET in window.shown + server.shown:
    fail("the secret is on the screen")
plaid.terminate()
if faults:
    print("--- calls to the made-up Plaid\n" + (work / "calls.log").read_text() + "--- server\n" + server.shown)
    sys.exit(f"{len(faults)} steps are wrong")
print("PRACTICE OK   the trial page, word for word, in zsh")
