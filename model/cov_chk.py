import os
"""Which accounts must a correction say again? Each rule against RIGHT = the same bank messages told to a fresh engine in which every feed was placed
in its final account from the start. usage: cov.py <depth> <start: X|XY|XYZ|Z> <side 0|1> <part> <parts>; env SWAP, CONNS"""
import types, sys, json, time, itertools
from collections import Counter
T = types.ModuleType('t'); exec(open('enum7.py').read().replace('\nmain()', '\n'), T.__dict__)
from cases412 import O
from engine import E
from world import World
RULES = ['closed', 'ref'] + ['slim'] * int(os.environ.get('SLIM', '0')) + ['short'] * int(os.environ.get('SHORT', '0')) + os.environ.get('VARIANTS', '').split()
class W(World):
    ops = ()
    def clone(self):
        n = World.clone(self); n.__class__ = W; n.two, n.unnamed, n.ops = self.two, self.unnamed, self.ops; return n
    def split(self):
        if 'base' in self.eng:
            b = self.eng['base']; self.eng = {}
            for k in RULES:
                self.eng[k] = x = b.clone(); x.o = frozenset(O[k])
    def connect(self, c, lst, mp):
        World.connect(self, c, lst, mp); self.ops += (('connect', c, tuple(lst.values())),)
    def sync(self, c):
        rem, snt = self.pending(c)
        if rem or snt:
            self.ops += (('sync', c, tuple(d for _, d, _ in rem), tuple((f, d, a) for f, d, _, a in snt)),)
        World.sync(self, c, rem, snt)
    def remove(self, c):
        World.remove(self, c); self.ops += (('remove', c),)
    def replace(self, c, real, new):
        old = self.lists[c][real]; World.replace(self, c, real, new); self.ops += (('replace', old, (c, new)),)
class Rec(E):
    """Two feeds of one account can both be listed here, so what is listed is kept beside the accounts."""
    def named(self, f): return f in self.listed
def fresh(w):
    e = next(iter(w.eng.values())); hold = {f: h[-1] for f, h in e.hold.items()}
    r = Rec(O['ref'] + ('holder',)); r.listed = set()
    r.begin('connect')
    for a in e.acc: r.new_account(None)
    r.finish()
    for o in w.ops:
        if o[0] == 'connect':
            r.begin('connect'); r.conn[o[1]] = None
            r.listed |= {(o[1], f) for f in o[2]}
            for f in o[2]: r.set_feed(hold[(o[1], f)], (o[1], f), False); r.give((o[1], f), hold[(o[1], f)])
            r.finish()
        elif o[0] == 'sync': r.sync(o[1], list(o[2]), list(o[3]))
        elif o[0] == 'remove': r.remove(o[1])
        else: r.begin('connect'); r.listed ^= {o[1], o[2]}; r.set_feed(hold[o[2]], o[2], False); r.give(o[2], hold[o[2]]); r.finish()
    return r.totals()
def start(kind):
    lst = {r: 'P%d' % (i + 1) for i, r in enumerate(kind)}
    w = W({'main': O['main'], 'base': O['ref']}); w.two, w.unnamed = len(lst) > 1, frozenset()
    w.connect('1', lst, {f: None for f in lst.values()}); w.log.append('connect 1 listing %s' % lst)
    return w
def states(w, side, d, part=0, parts=1, level=0):
    yield w
    if not d: return
    for i, (label, f) in enumerate(T.steps(w, side, T.CONNS)):
        if level == 1 and parts > 1:
            C[0] += 1
            if C[0] % parts != part: continue
        n = w.clone()
        if label.startswith('correct'): n.split()
        n.log.append(label); f(n)
        yield from states(n, side, d - 1, part, parts, level + 1)
C = [0]; CHK = Counter()
from engine import posted
import check2
from plain import plain
TWO = Counter()
PONLY = not any(k in os.environ for k in ('ALL',))
def look(w, note):
    if PONLY and not any(t in x for x in w.log for t in os.environ.get('WORD', 'pending').split('|')): return
    CHK['histories with a pending statement'] += 1; CHK['of these corrected'] += 'base' not in w.eng
    e = next(iter(w.eng.values())); hold = {f: h[-1] for f, h in e.hold.items()}
    corr = 'base' not in w.eng
    ver = {k: x.totals() for k, x in w.eng.items()}
    h = plain(w); TWO['histories'] += 1
    for x in {n.split(':')[0] for n in check2.least(h)['notes']}: TWO['note ' + x] += 1
    for k, t in ver.items():
        for limit, a, got, least in check2.check(h, t): note(k, 'SECOND CHECKER: %s BELOW' % limit, (a, got, least), w)
    clean = not any('(only' in x for x in w.log) and not any(any(w.pending(c)) for c in w.live_conns())
    if not corr:
        for x in range(len(e.acc)):
            if ver['base'][x] != ver['main'][x]:
                up = w.told(hold).get(x, (0, 0)); worse = max(0, up[0] - ver['base'][x], ver['base'][x] - up[1]) > max(0, up[0] - ver['main'][x], ver['main'][x] - up[1])
                note('base', 'differs from the old sync, %s' % ('WORSE' if worse else 'nearer to the bank'), (x, dict(+Counter(ver['main'])), dict(+Counter(ver['base']))), w)
        lim = w.told(hold)
        for x, K in [(x, K) for x in range(len(e.acc)) for K in ('main', 'base')]:
            lo, up = lim.get(x, (0, 0)); v = ver[K][x]; CHK['uncorrected totals of main against the messages'] += 1; CHK['of these a range'] += lo != up
            if not lo <= v <= up: note(K, 'sync %s the messages' % ('BELOW' if v < lo else 'above'), (x, v, (lo, up)), w)
        return
    right = fresh(w); seen = set()
    for a in range(len(e.acc)):
        for k in RULES:
            x = ver[k][a]
            if k not in ('closed', 'ref') and x != ver['closed'][a]: note(k, 'OTHER TOTAL than the whole rule', (a, x, ver['closed'][a]), w)
            if x != right[a]: note(k, 'account %s the replay from the start' % ('lower than' if x < right[a] else 'higher than'), (a, x, right[a]), w)
            if x != ver['ref'][a]: note(k, 'differs from the full replay', (a, x, ver['ref'][a]), w)
        reals = {w.real[f] for f, h in hold.items() if h == a}
        on = [f for f, h in hold.items() if h == a and f in w.listed_now()]
        if len(reals) == 1 and on and clean:
            seen.add(a); truth = sum(m for q, m in w.names.values() if q in reals and posted(m))
            for k, x in [('right', right[a])] + [(k, ver[k][a]) for k in RULES]:
                if x != truth: note(k, 'account %s the real purchases' % ('BELOW' if x < truth else 'above'), (a, x, truth), w)
    CHK['accounts of corrected histories'] += len(e.acc); CHK['accounts checked against the real purchases'] += len(seen); CHK['histories with an account checked'] += bool(seen); CHK['histories with every account that holds money checked'] += all(a in seen for a in range(len(e.acc)) if right[a] or ver['closed'][a]); CHK['histories with money'] += any(right.values()); CHK['with money, a checked account holds some'] += any(right[a] for a in seen)
    lim = w.told(hold); CHK['accounts checked against the messages'] += len(e.acc)
    for a in range(len(e.acc)):
        lo, up = lim.get(a, (0, 0)); CHK['of these with one exact right total'] += lo == up; CHK['of these exact and not zero'] += lo == up > 0
        for k in RULES:
            x = ver[k][a]
            if x < lo or x > up: note(k, 'account %s the messages' % ('BELOW' if x < lo else 'above'), (a, x, (lo, up)), w)
    pure = {}
    for f, h in hold.items(): pure.setdefault(h, set()).add(w.real[f])
    if clean and all(len(r) == 1 for r in pure.values()):
        true = sum(m for r, m in w.names.values() if posted(m))
        CHK['histories with the sum checked (not below)'] += 1
        for k, t in [('right', right)] + list(ver.items()):
            if sum(t.values()) < true: note(k, 'answers right, SUM BELOW real', (sum(t.values()), true), w)
def walks(seed, seconds, length):
    """Random histories: a step kind is drawn first, so corrections, moves and replacements come as often as purchases."""
    import random
    rnd = random.Random(seed); end = time.time() + seconds; T.MAXP = 3
    while time.time() < end:
        kind = rnd.choice(['X', 'XY', 'XYZ', 'XYZ', 'Z']); T.CONNS = rnd.choice((1, 2, 2, 3)); w = start(kind)
        for _ in range(rnd.randint(4, length)):
            groups = {}
            for i, (l, f) in enumerate(T.steps(w, True, T.CONNS)): groups.setdefault(l.split()[0], []).append(i)
            if not groups: break
            i = rnd.choice(groups[rnd.choice(sorted(groups))])
            label, f = next(itertools.islice(T.steps(w, True, T.CONNS), i, None))
            n = w.clone()
            if label.startswith('correct'): n.split()
            n.log.append(label); f(n); w = n
            yield w
def run(depth, kind, side, part, parts):
    fails, short, cnt = {k: Counter() for k in ['main', 'base', 'right'] + RULES}, {}, Counter()
    t0 = time.time()
    def note(k, what, v, w):
        fails[k][what] += 1; q = (k, what)
        if q not in short or len(short[q][1]) > len(w.log): short[q] = (v, w.log[:])
    for w in (walks(part, parts, depth) if kind == 'rnd' else states(start(kind), side, depth, part, parts)):
        cnt['histories'] += 1; cnt['corrected'] += 'base' not in w.eng; cnt['with two moves of one purchase and a correction'] += 'base' not in w.eng and any(sum(x.startswith('move %s ' % p) for x in w.log) > 1 for p in 'pqr'); cnt['with a move and a correction'] += 'base' not in w.eng and any(x.startswith('move') for x in w.log)
        look(w, note)
    print(json.dumps(dict(cnt)), 'sec', round(time.time() - t0))
    print(json.dumps(CHK))
    for k in fails: print('%-7s' % k, dict(fails[k]))
    for (k, r), (v, log) in sorted(short.items(), key=str): print('  %-7s %s %s | %s' % (k, r, v, '; '.join(log)))
if __name__ == '__main__': run(int(sys.argv[1]), sys.argv[2], sys.argv[3] == '1', int(sys.argv[4]), int(sys.argv[5]))
