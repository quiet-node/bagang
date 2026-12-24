"""Where do two readings of one switch give different totals? usage: sep.py <seed> <seconds> <length> <switch>"""
import sys, time, itertools, collections, engine
import run4 as R
T, c = R.T, R.c
seed, seconds, length, name = int(sys.argv[1]), int(sys.argv[2]), int(sys.argv[3]), sys.argv[4]
def tot(w): return {k: {a: v for a, v in e.totals().items() if v} for k, e in w.eng.items()}
n, found, seen, last, twin = 0, collections.Counter(), {}, None, None
setattr(engine, name, 0)
for w in R.walks(seed, seconds, length):
    n += 1; log = w.log
    try:
        setattr(engine, name, 1)
        if len(log) == 2: twin = c.start(''.join(sorted(eval(log[0][len('connect 1 listing '):].split('}')[0] + '}'))))
        if twin is None: continue
        f = next((f for l, f in T.steps(twin, True, T.CONNS) if l == log[-1]), None)
        if f is None: found['step not offered'] += 1; twin = None; continue
        twin = twin.clone()
        if log[-1].startswith('correct'): twin.split()
        twin.log.append(log[-1]); f(twin); a, b = tot(w), tot(twin)
        if a != b:
            es = next(iter(w.eng.values())); told = w.told({f: h[-1] for f, h in es.hold.items()})
            for k in a:
                if a[k] != b[k]:
                    def off(x): return sum(max(0, lo - x.get(i, 0)) for i, (lo, up) in told.items()), sum(max(0, v - told.get(i, (0, 0))[1]) for i, v in x.items())
                    q = (k, '0: below %d above %d' % off(a[k]), '1: below %d above %d' % off(b[k])); found[q] += 1
                    if q not in seen or len(seen[q][0]) > len(log): seen[q] = (log[:], a[k], b[k], told)
            twin = None
    finally: setattr(engine, name, 0)
print('histories', n)
for q, v in found.most_common(): print(v, q)
for q, (l, a, b, t) in seen.items(): print(q, '| 0:', a, '| 1:', b, '| told', t, '|', '; '.join(l))
