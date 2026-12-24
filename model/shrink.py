"""Collect wrong totals the script cannot name in random histories, cut every history to the fewest steps that still show it, print each once.
usage: shrink.py <seed> <seconds> <length> <only these words in what, |-separated>"""
import sys, time, json
from collections import Counter
import run4 as r, cov_chk as c
T = r.T; want = sys.argv[4].split('|'); seen = {}
def play(start, labs):
    T.MAXP = 3; T.CONNS = 3; T.PENDING = T.BACK = T.CHANGE = 1; w = c.start(start)
    for lab in labs:
        f = next((f for l, f in T.steps(w, True, 3) if l == lab), None)
        if f is None: return None
        w = w.clone()
        if lab.startswith('correct'): w.split()
        w.log.append(lab); f(w)
    return w
def faults(w):
    out = {}
    def note(k, what, v, w):
        if k in ('closed', 'base', 'right') and any(x in what for x in want) and r.kind(w, k, what, v) == 'NOT EXPLAINED': out[(k, what)] = v
    c.look(w, note); return out
def cut(start, labs, q):
    again = True
    while again:
        again = False
        for i in range(len(labs)):
            less = labs[:i] + labs[i + 1:]; w = play(start, less)
            if w is not None and q in faults(w): labs, again = less, True; break
        if not again:
            for less_start in ('X', 'XY'):
                if len(less_start) < len(start):
                    w = play(less_start, labs)
                    if w is not None and q in faults(w): start, again = less_start, True; break
    return start, labs
n = 0
for w in r.walks(int(sys.argv[1]), int(sys.argv[2]), int(sys.argv[3])):
    n += 1; fs = faults(w)
    if not fs or len(seen) > 400: continue
    st = ''.join(sorted(eval(w.log[0].split('listing ')[1])))
    for q in fs:
        p = play(st, w.log[1:])
        if p is None or q not in faults(p): seen.setdefault(('not again',) + q, [0, '; '.join(w.log), fs[q]])[0] += 1; continue
        s, labs = cut(st, w.log[1:], q); k = q + (s, '; '.join(labs))
        seen.setdefault(k, [0, '', faults(play(s, labs))[q]])[0] += 1
print('histories', n)
for k, v in sorted(seen.items(), key=lambda x: (x[0][:2], len(x[0][-1]))): print(v[0], *k[:2], v[2], '|', *k[2:], v[1])
