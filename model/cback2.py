"""Like cback.py, but the bank sends only part of its news in about half of the updates, in either order.
usage: cback2.py <seed> <seconds> <length>
said = the real purchases, each once, that the bank reports now under any identifier of a live connection, with the amount it has now.
A state is judged when no withdrawal is waiting. Then every live connection sends everything it still has (heal), old names withdrawn or not."""
import os, sys, collections, random, world, run4 as r
from engine import PEND
_pending = world.World.pending
def short_past(w, conn, x):
    """PART=1: a connection made after a purchase never sends it in half of the cases (the bank gives a new connection a short past)."""
    at = next((i for i, l in enumerate(w.log) if l.startswith('connect %s ' % conn)), 0)
    return any(l.startswith('buy %s ' % x) for l in w.log[:at]) and random.Random(repr((os.environ.get('SALT'), w.log[:at + 1], x))).random() < .5
def pending(self, conn):
    rem, snt = _pending(self, conn)
    z = random.Random(os.environ.get('SALT', '') + repr((self.log, conn)))
    if len(snt) > 1 and z.random() < .5: snt = snt[::-1]
    if len(snt) > 1 and z.random() < .5: snt = snt[:z.randint(1, len(snt) - 1)]
    elif snt and z.random() < .25: snt = []
    if os.environ.get('PART'): snt = [s for s in snt if not short_past(self, conn, s[2])]
    return rem, snt
world.World.pending = pending
def listed(w): return {(c, real) for c in w.live_conns() for real in w.lists[c]}
def said(w):
    L, ids, t = listed(w), collections.defaultdict(set), 0
    for d, a in w.sent.items():
        if a is not None and d in w.owner and w.owner[d][0] in w.live_conns():
            x = d.split('.')[-1]
            if x.count("'") == w.ver.get(x.rstrip("'"), 0): ids[x.rstrip("'")].add((w.owner[d][0], a))
    for x, (acc, a) in w.names.items():
        if a is not None and abs(a) < PEND // 2 and any(b == a and (c, acc) in L for c, b in ids[x]): t += a
    return t
def heal(w, drop):
    n = w.clone()
    for c in n.live_conns():
        now = {}
        for real_, f in n.lists[c].items():
            for x, (acc, a) in n.names.items():
                if acc == real_ and a is not None: now[n.idn.get((f, x), f[1] + '.' + x) + "'" * n.ver.get(x, 0)] = (f, x, a)
        gone = [(n.owner[d], d, None) for d, a in n.sent.items() if a is not None and n.owner.get(d, (0,))[0] == c and d not in now] if drop else []
        world.World.sync(n, c, gone, [(f, d, x, a) for d, (f, x, a) in now.items()])
    return n
def back(w):
    old = set()
    for l in w.log:
        if l.startswith('replace '):
            a, b = l.split(',')[0].split()[1::2]
            if b in old: return 1
            old.add(a)
    return 0
seen, C, short = set(), collections.Counter(), {}
for w in r.walks(int(sys.argv[1]), int(sys.argv[2]), int(sys.argv[3])):
    k = '; '.join(w.log)
    if k in seen: continue
    seen.add(k); b = back(w); g0 = 'come-back' if b else 'replaced, no come-back' if 'replace ' in k else 'no replacement'
    if any(c not in w.live_conns() for c in w.lists): C['bank removed, not judged'] += 1; continue
    if any(_pending(w, c)[0] for c in w.live_conns()): C['withdrawal waiting, not judged'] += 1; continue
    R = said(w); C[g0 + ': judged'] += 1
    for name in ('main', 'base'):
        t = sum(w.eng[name].totals().values())
        if t >= R: continue
        g = g0 + ': ' + name + ' TOO LOW'; C[g] += 1
        for how, drop in (('all sent', 0), ('all sent, old names withdrawn', 1)):
            h = heal(w, drop); u = sum(h.eng[name].totals().values()); H = said(h); s = '%s; %s: %s' % (g, how, 'heals' if u >= H else 'STAYS LOW'); C[s] += 1
            if s not in short or len(k) < len(short[s][0]): short[s] = (k, 'sum', t, 'said', R, 'after', u, 'of', H, dict(w.sent))
for k, v in sorted(C.items()): print(v, k)
for s, x in sorted(short.items()): print('SHORTEST', s, '|', *x)
