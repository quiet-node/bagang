"""Plays random histories without a replaced identifier on the real engine. usage: real.py <test program> <seed> <seconds> <length>
Every total after every step is compared with the model's; the model's totals were held against both checkers when they were made."""
import os, re, subprocess, sys, time, collections
prog, seed, seconds, length = sys.argv[1], int(sys.argv[2]), int(sys.argv[3]), sys.argv[4]
end = time.time() + seconds; sums, why, shown, low, kinds, broken = collections.Counter(), collections.Counter(), [], 0, collections.Counter(), []
TEST = 'the_engine_counts_what_the_model_counts'; N = os.cpu_count() or 2
def play(name, part): return subprocess.Popen([prog, TEST, '--nocapture'], env={**os.environ, 'MODEL_PART': str(part), 'MODEL_HISTORIES': name}, stdout=open(name + '.out%d' % part, 'w'), stderr=subprocess.STDOUT)
def read(name, part):
    text = open(name + '.out%d' % part, errors='replace').read(); m = re.search(r'histories (\d+), totals compared (\d+), different (\d+)', text)
    if not m: broken.append(text[-600:]); return 0, 0, 0, ''
    return int(m[1]), int(m[2]), int(m[3]), text[m.end():]
# the comparison must be able to fail: one wrong expected total is found
subprocess.run([sys.executable, 'gen11.py', str(seed - 1), 'fault.txt', '2', '20', length], check=True)
lines = open('fault.txt').read().split('\n'); at = max(i for i, l in enumerate(lines) if l.startswith('= ')); lines[at] = '= 1' + lines[at][2:]; open('fault.txt', 'w').write('\n'.join(lines))
for p in (0, 1): play('fault.txt', p).wait()
assert sum(read('fault.txt', p)[2] for p in (0, 1)) == 1, 'a wrong expected total was not found'
r = 0
while time.time() < end:
    names = ['r%d_%d.txt' % (r, i) for i in range(max(1, N // 2))]
    for p in [subprocess.Popen([sys.executable, 'gen11.py', str(seed * 100000 + r * 10 + i), n, '1500', '120', length], stdout=open(n + '.gen', 'w'), stderr=subprocess.STDOUT) for i, n in enumerate(names)]: p.wait()
    for n in names:
        g = open(n + '.gen').read(); m = re.search(r'distinct histories (\d+) of \d+ (\{.*?\}) model too low: (\d+) (.*)', g)
        if not m: broken.append(g[-600:]); continue
        kinds.update(eval(m[2])); low += int(m[3]); 
        if int(m[3]): print('MODEL TOO LOW', m[4][:900], flush=True)
    jobs = [(n, p, play(n, p)) for n in names for p in (0, 1)]
    for n, p, j in jobs:
        j.wait(); h, t, d, text = read(n, p); sums.update(histories=h, totals=t, different=d)
        if d:
            for one in re.split(r'(?m)^(?=line \d+: )', text)[1:]:
                m = re.search(r'line \d+: .*', one)
                if m:
                    k = re.sub(r'\d+', 'n', m[0])[:90]; why[k] += 1
                    if why[k] <= 3: shown.append(one[:1800]); print('DIFFERENT', one[:1800], flush=True)
    for n in names:
        for x in (n, n + '.gen', n + '.out0', n + '.out1'): os.path.exists(x) and os.remove(x)
    r += 1
    if broken: break
print('REAL ENGINE', dict(sums), 'model too low', low); print('held', dict(kinds)); print('reasons', why.most_common(20)); print('broken', broken[:2])
sys.exit(bool(broken or low or sums['different'] or not sums['histories']))
