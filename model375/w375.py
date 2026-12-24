"""Every short history of #375: the bank replaces an identifier, goes back, lists two accounts; the engine places by the rule of ADR-0013 decision 5
and the owner answers, rightly or wrongly. usage: w375.py <depth> <kinds> <conns> <part> <parts> <rules>    env WINDOW=1, READ=0|1 (list read for a bare withdrawal), WRONG=0|1, FIX=0|1 (corrections)"""
import sys, os, time, json, itertools, random
from collections import Counter
from engine import E
from world import World
U = ('passes', 'along', 'entry')
F4 = ('narrow_own', 'then', 'chunk')
R = {'main': (), 'v2': U + ('age2', 'holder'), 'form4': U + F4 + ('holder',), 'full': U + F4 + ('age2', 'holder'),
     'bare': F4 + ('age2', 'holder'), '-passes': ('along', 'entry') + F4 + ('age2', 'holder'), '-along': ('passes', 'entry') + F4 + ('age2', 'holder'),
     'apart': ('entry', 'apart') + F4 + ('age2',), 'apart-age': ('entry', 'apart') + F4, 'apart-entry': ('apart', 'age2') + F4,
     'slim': ('entry',) + F4 + ('age2',), 'noage': ('entry',) + F4,
     'cand': U + ('narrow_own', 'chunk', 'silent', 'moved', 'closed', 'age2'), 'cands': ('entry', 'narrow_own', 'chunk', 'silent', 'moved', 'closed', 'age2'), 'cand-age': U + ('narrow_own', 'chunk', 'silent', 'moved', 'closed'),
     '-entry': ('passes', 'along') + F4 + ('age2', 'holder'), '-holder': U + F4 + ('age2',)}
WINDOW, READ, WRONG, FIX = (int(os.environ.get(k, d)) for k, d in (('WINDOW', 0), ('READ', 1), ('WRONG', 1), ('FIX', 1)))
DROP = int(os.environ.get('DROP', 0))      # when the list is read, an account whose feed it no longer has stops naming it
BACK = int(os.environ.get('BACK', 0))      # an identifier that comes back goes on in the account that holds its purchases, when no listed feed supplies that one
SHORT = int(os.environ.get('SHORT', 0))    # steps where one list lacks an account that is on a later one
REFUSE = int(os.environ.get('WREF', 0))  # a correction or an answer never puts two identifiers that were listed side by side into one account
OVERLAP = int(os.environ.get('OVERLAP', 0))
MOVE = int(os.environ.get('MOVE', 0))      # a feed placed in another account than the one it belongs to takes its purchases along, as a correction does
class Ask(Exception): pass
def refused(e, f, a):
    if not REFUSE or a is None: return False
    if REFUSE == 2:  # only while the account is still supplied by an identifier that was listed beside `f`
        g = e.acc[a][0]
        return bool(g) and not e.acc[a][1] and g != f and e.beside(f, g)
    return any(h[-1] == a and e.beside(f, g) for g, h in e.hold.items())

class W(World):
    def __init__(self, sets):
        World.__init__(self, sets); self.dig = {}; self.accd = []; self.hush = set(); self.stale = frozenset(); self.wrong = False; self.last = {}
    def clone(self):
        n = World.clone(self); n.__class__ = W
        n.dig = dict(self.dig); n.accd = self.accd[:]; n.hush = set(self.hush); n.wrong = self.wrong; n.main = self.main.clone() if self.main else None; n.cut = dict(self.cut); n.stale = self.stale
        return n
    main = None
    reads = True
    cut = {}
    def first(self): return next(iter(self.eng.values()))
    # ---- the rule
    def ask(self, conn):
        """(feeds to place, their choices): one choice when the rule decides, else every unsupplied account and new."""
        e = self.first(); listed = list(self.lists[conn].values())
        unknown = [f for f in listed if not e.named(f)]
        def supplied(a):
            f = e.acc[a][0]
            return f is not None and e.conn[f[0]] is None and f in self.lists[f[0]].values()
        left = [a for a in range(len(e.acc)) if not supplied(a)]
        cont = {}
        if BACK:
            home = {f: e.hold[f][-1] for f in unknown if e.hold.get(f)}
            cont = {f: a for f, a in home.items() if a in left and list(home.values()).count(a) == 1}
            left = [a for a in left if a not in cont.values()]
        for f in [f for f in unknown if f not in cont]:
            alike = [g for g in unknown if g not in cont and self.dig[g] == self.dig[f]]; old = [a for a in left if self.accd[a] == self.dig[f]]
            if len(alike) == 1 and len(old) == 1: cont[f] = old[0]
        left = [a for a in left if a not in cont.values()]
        return unknown, [[cont[f]] if f in cont else [a for a in left if not refused(e, f, a)] + [None] for f in unknown]
    def answers(self, conn):
        unknown, ch = self.ask(conn)
        for m in itertools.product(*ch):
            used = [a for a in m if a is not None]
            if len(set(used)) == len(used): yield dict(zip(unknown, m)), any(len(c) > 1 for c in ch)
    def right(self, f, a):
        """Whether `a` is where the real account of `f` is now, or new when it is nowhere."""
        e = self.first(); mine = {h[-1] for g, h in e.hold.items() if self.real[g] == self.real[f]}
        return a in mine if mine else a is None
    def put(self, e, mapping):
        moved = []
        for f, a in mapping.items():
            if a is None: e.acc.append((None, False)); a = len(e.acc) - 1
            if MOVE and e.hold.get(f) and e.hold[f][-1] != a: moved.append((f, a))
            old = e.acc[a][0]
            e.name_now(a, f)
        return moved
    def needs(self, conn, rem, snt):
        e = self.first(); now = self.lists[conn].values()
        if READ == 3: return True
        return any(not e.named(f) for f, *_ in snt) or READ == 1 and any(f in now and not e.named(f) for f, *_ in rem) or READ == 2 and rem and any(not e.named(f) for f in now)
    # ---- bank
    def pending(self, conn):
        rem, snt = [], []
        for r, f in sorted(self.lists[conn].items()):
            for x, (real, amt) in self.names.items():
                if real != r[0] or (f, x) in self.hush: continue
                d = f[1] + '.' + x; was = self.sent.get((conn, d))
                if amt is None:
                    if was is not None: rem.append((f, d, x))
                elif was != amt: snt.append((f, d, x, amt))
        for f, d in sorted(self.stale):
            if f[0] == conn and self.sent.get((conn, d)) is not None: rem.append((f, d, None))
        return rem, snt
    def step(self, conn, mapping=None):
        """One sync. Raises Ask when the owner must answer first."""
        rem, snt = self.pending(conn)
        if not rem and not snt: return
        if mapping is None and self.needs(conn, rem, snt):
            raise Ask
        self.t += 1; self.active[self.t] = self.listed_now()
        for f, d, x in rem: self.sent[(conn, d)] = None; self.msgs.append((self.t, f, d, None))
        for f, d, x, a in snt: self.sent[(conn, d)] = a; self.msgs.append((self.t, f, d, a))
        self.stale = frozenset(s for s in self.stale if s[0][0] != conn)
        if DROP and self.reads and (rem or mapping or READ == 3):
            for e in self.eng.values():
                gone = [i for i, x in enumerate(e.acc) if x[0] and x[0][0] == conn and x[0] not in self.lists[conn].values()]
                if gone:
                    e.begin('drop')
                    for i in gone: e.set_feed(i, None, False)
                    e.finish()
        held = self.first().hold
        if mapping:
            mapping = dict(sorted(mapping.items(), key=lambda m: (m[0] not in held, m[0])))
            for f, a in mapping.items():
                if a is None: self.accd.append(self.dig[f])
                else: self.accd[a] = self.dig[f]
        for e in self.eng.values():
            goes = dict(mapping) if mapping else None
            if MOVE and mapping:
                for f, a in mapping.items():
                    if e.hold.get(f) and e.hold[f][-1] != a:
                        goes[f] = e.correct(f, a)
            e.sync(conn, [d for _, d, _ in rem], [(f, d, a) for f, d, _, a in snt], (lambda e=e, goes=goes: self.put(e, goes)) if goes else None)

def advance(w, conns):
    """Runs the syncs of `conns`; every answer of the owner is a branch."""
    if not conns: yield w; return
    c = conns[0]
    try:
        w.step(c)
        yield from advance(w, conns[1:])
    except Ask:
        for m, asked in w.answers(c):
            ok = all(w.right(f, a) for f, a in m.items())
            if not ok and not WRONG and asked: continue
            n = w.clone(); n.step(c, m)
            n.log.append('(%s%s%s)' % ('asked, ' if asked else '', ', '.join('%s is %s' % (f[1], 'new' if a is None else a) for f, a in m.items()), '' if ok else ', WRONG'))
            n.wrong |= not ok
            yield from advance(n, conns[1:])

def both(w, act):
    """Applies a step of the bank to the world and to main's own world."""
    act(w)
    if w.main: act(w.main)

class M(W):
    """Main in the same history: an update with an unknown identifier is refused as a whole and the bookmark stays."""
    reads = False
    def step(self, conn, mapping=None):
        rem, snt = self.pending(conn); e = self.first()
        if any(not e.named(f) for f, *_ in snt): return
        W.step(self, conn, {})
    def clone(self):
        n = W.clone(self); n.__class__ = M; return n
    def needs(self, *a): return False

def steps(w, conns, maxp):
    live = w.live_conns(); k = len(w.names); listed = {r[0] for c in live for r in w.lists[c]}
    def go(label, act, sync=True):
        def f(n):
            both(n, act); n.log.append(label)
            if n.main:
                for c in live:
                    if c in n.main.live_conns(): n.main.step(c)
            yield from advance(n, [c for c in n.live_conns()] if sync else [])
        return f
    if k < maxp:
        for r in sorted(listed):
            x = 'pqr'[k]
            yield go('buy %s 100%s' % (x, '' if len(listed) == 1 else ' in ' + r), lambda n, x=x, r=r: n.names.__setitem__(x, (r, 100)))
    for x, (r, amt) in w.names.items():
        if amt is None or r not in listed: continue
        yield go('change %s to %d' % (x, 109 - amt), lambda n, x=x, r=r, a=109 - amt: n.names.__setitem__(x, (r, a)))
        yield go('cancel %s' % x, lambda n, x=x, r=r: n.names.__setitem__(x, (r, None)))
    for c in live:
        for r, f in sorted(w.lists[c].items()):
            if len(r) > 1: continue
            olds = sorted({g for g in w.real if g[0] == c and w.real[g] == r and g not in w.lists[c].values()})
            fresh = (c, 'P%s%d' % (r, 1 + sum(1 for g in w.real if w.real[g] == r)))
            for g in olds + ([fresh] if len(olds) < 1 else []):
                for d in ({w.dig[f], 'n%s%s' % (r, g[1])} if g == fresh else {w.dig[g]}):
                    for style in ('', ', withdraws under the old one') + ((', sends only new ones',) if WINDOW and g == fresh else ()):
                        def act(n, c=c, r=r, f=f, g=g, d=d, style=style):
                            n.lists[c][r] = g; n.real[g] = r; n.dig[g] = d; n.note_beside()
                            if 'withdraws' in style: n.stale |= {(f, k[1]) for k, v in n.sent.items() if k[0] == c and v is not None and k[1].split('.')[0] == f[1]}
                            else: n.stale = frozenset(s for s in n.stale if s[0] != g)
                            if 'only' in style: n.hush |= {(g, x) for x in n.names}
                        yield go('%s replaces %s%s%s' % (g[1], f[1], '' if d == w.dig[f] else ' with other digits', style), act)
        if len(w.lists[c]) < 2:
            r = 'Y' if 'X' in w.lists[c] else 'X'; f = (c, 'P%s%d' % (r, 1 + sum(1 for g in w.real if w.real[g] == r)))
            for d in ('n' + r, w.dig[next(iter(w.lists[c].values()))]):
                def act(n, c=c, r=r, f=f, d=d): n.lists[c][r] = f; n.real[f] = r; n.dig[f] = d; n.note_beside()
                yield go('%s appears%s' % (f[1], '' if d == 'n' + r else ' with the same digits'), act)
        if OVERLAP:
            for r, f in sorted(w.lists[c].items()):
                if len(r) > 1:
                    def off(n, c=c, r=r): del n.lists[c][r]
                    yield go('%s goes from the list' % f[1], off)
                elif r + '+' not in w.lists[c]:
                    g = (c, 'P%s%d' % (r, 1 + sum(1 for g in w.real if w.real[g] == r)))
                    def two(n, c=c, r=r, f=f, g=g): n.lists[c][r + '+'] = f; n.lists[c][r] = g; n.real[g] = r; n.dig[g] = n.dig[f]; n.note_beside()
                    yield go('%s beside %s for one account' % (g[1], f[1]), two)
        if SHORT:
            for r, f in sorted(w.lists[c].items()):
                if len(w.lists[c]) < 2 or len(r) > 1: continue
                def out(n, c=c, r=r): del n.lists[c][r]
                yield go('%s is left out of the list' % f[1], out)
            for r in sorted({w.real[g] for g in w.real if g[0] == c} - set(w.lists[c])):
                g = max(g for g in w.real if g[0] == c and w.real[g] == r)
                def back(n, c=c, r=r, g=g): n.lists[c][r] = g; n.note_beside()
                yield go('%s is on the list again' % g[1], back)
        def rm(n, c=c): n.remove(c)
        yield go('remove %s' % c, rm)
    if not live and len(w.lists) < conns:
        c = str(len(w.lists) + 1); old = w.lists[str(len(w.lists))]
        for lst in {tuple(sorted(old)), ('X',)}:
            for same in (1, 0):
                def act(n, c=c, lst=lst, old=old, same=same):
                    n.lists[c] = {}
                    for e in n.eng.values(): e.begin('connect'); e.conn[c] = None; e.finish()
                    for r in lst:
                        f = (c, 'Q%s%s' % (r, c)); n.lists[c][r] = f; n.real[f] = r; n.dig[f] = n.dig[old[r]] if same and r in old else 'c' + c + r
                    n.note_beside()
                def f(n, act=act, c=c, lst=lst, same=same):
                    act(n); n.log.append('connect %s with %s%s' % (c, ' and '.join(lst), '' if same else ', other digits')); n.main = None
                    for m, asked in n.answers(c):
                        ok = all(n.right(f, a) for f, a in m.items())
                        if not ok and not WRONG and asked: continue
                        z = n.clone()
                        for f, a in m.items():
                            if a is None: z.accd.append(z.dig[f])
                            else: z.accd[a] = z.dig[f]
                        for e in z.eng.values(): e.begin('connect'); z.put(e, m); e.finish()
                        z.log.append('(%s%s)' % (', '.join('%s is %s' % (f[1], 'new' if a is None else a) for f, a in m.items()), '' if ok else ', WRONG')); z.wrong |= not ok
                        yield from advance(z, [c])
                yield f
    if FIX:
        e = w.first()
        for f in sorted(e.hold):
            for to in list(range(len(e.acc))) + [None]:
                if to is None and len(e.acc) >= 4 or not e.can_correct(f, to) or refused(e, f, to): continue
                def g(n, f=f, to=to):
                    frm = n.first().hold[f][-1]
                    if to is None: n.accd.append(n.dig[f])
                    elif n.first().named(f): n.accd[to] = n.dig[f]
                    for x in n.eng.values(): x.correct(f, to)
                    n.log.append('correct %s to %s' % (f[1], 'new' if to is None else to)); n.main = None
                    yield n
                yield g

def main():
    length = int(sys.argv[1][1:]) if sys.argv[1][0] == 'r' else 0      # r<length>: random walks, part = seed, parts = seconds
    depth, maxp, conns, part, parts, rules = 0 if length else int(sys.argv[1]), int(sys.argv[2]), int(sys.argv[3]), int(sys.argv[4]), int(sys.argv[5]), sys.argv[6].split(',')
    t0 = time.time(); cnt = Counter(); fails = {k: Counter() for k in rules}; short = {}
    w = W({k: R[k] for k in rules}); w.cut = {}; m = M({'main': ()}); m.cut = {}; w.main = m
    for z in (w, m): z.connect('1', {'X': 'PX1'}, {'PX1': None}); z.dig = {('1', 'PX1'): 'nX'}; z.accd = ['nX']
    def note(k, what, v, w):
        fails[k][what] += 1
        if (k, what) not in short or len(short[(k, what)][1]) > len(w.log): short[(k, what)] = (v, w.log[:])
    def look(w):
        cnt['histories'] += 1; e = w.first(); live = w.listed_now()
        corr = any(x.startswith('correct') for x in w.log); kind = 'wrong answer, ' if w.wrong else 'corrected, ' if corr else 'plain, '
        cnt[kind[:-2]] += 1
        hold = {f: h[-1] for f, h in e.hold.items()}; exp = w.told(hold); tot = {k: w.eng[k].totals() for k in rules}
        clean = not any(any(w.pending(c)) for c in w.live_conns()) and not w.hush
        fs = sorted(hold); fits = all((hold[f] == hold[g]) == (w.real[f] == w.real[g]) for f, g in itertools.combinations(fs, 2))
        kind = ('every feed where it belongs, ' if fits else 'feeds mixed, ') + kind
        low, high = sum(v[0] for v in exp.values()), sum(v[1] for v in exp.values())
        real = sum(v for q, v in w.names.values() if v and q in {w.real[f] for f in fs})
        for k in rules:
            if clean and sum(tot[k].values()) < min(real, low): note(k, kind + 'SUM BELOW THE BANK AND THE REAL PURCHASES', (sum(tot[k].values()), real, (low, high)), w)
        for k in rules:
            t = sum(tot[k].values())
            if not low <= t <= high: note(k, kind + 'SUM ' + ('BELOW' if t < low else 'above'), (t, (low, high)), w)
        for a in range(len(e.acc)):
            reals = {w.real[f] for f, h in hold.items() if h == a}
            on = [f for f, h in hold.items() if h == a and f in live]
            lo, up = exp.get(a, (0, 0))
            for k in rules:
                t = tot[k][a]
                if clean and len(reals) == 1 and on:
                    truth = sum(v for q, v in w.names.values() if q in reals and v)
                    if t != truth: note(k, kind + ('BELOW' if t < truth else 'above') + ' the real purchases', (a, t, truth, (lo, up)), w)
                if not lo <= t <= up: note(k, kind + ('BELOW' if t < lo else 'above') + ' what the messages allow', (a, t, (lo, up)), w)
        if w.main and not w.wrong and clean:
            truth = sum(v for q, v in w.names.values() if v); t0_ = sum(w.main.first().totals().values())
            if {w.real[f] for f in live} == {r for r, _ in w.names.values()} | {w.real[f] for f in live}:
                for k in rules:
                    t = sum(tot[k].values()); d, m = abs(t - truth), abs(t0_ - truth)
                    fails[k]['against main: ' + ('WORSE' if d > m else 'closer' if d < m else 'the same, right' if not d else 'the same, wrong')] += 1
                    if d > m: note(k, 'WORSE than main', (t, truth, 'main', t0_), w)
    def dfs(w, d, level):
        look(w)
        if d == 0: return
        for i, f in enumerate(steps(w, conns, maxp)):
            if level == 1:
                top[0] += 1
                if top[0] % parts != part: continue
            n = w.clone(); n.wrong = w.wrong
            for z in f(n): dfs(z, d - 1, level + 1)
    def walks():
        rnd, seen = random.Random(part), set()
        while time.time() - t0 < parts:
            z = w.clone(); z.wrong = w.wrong
            for _ in range(length):
                todo = list(steps(z, conns, maxp)); rnd.shuffle(todo)
                for f in todo:
                    n = z.clone(); n.wrong = z.wrong
                    after = list(f(n))
                    if after: break
                else: break
                z = rnd.choice(after)
                key = '; '.join(z.log)
                if key in seen: continue
                seen.add(key); look(z)
        cnt['distinct'] = len(seen)
    top = [0]
    if length: walks()
    else: dfs(w, depth, 0)
    print(json.dumps({'args': sys.argv[1:6], 'sec': round(time.time() - t0), 'count': cnt}))
    for k in rules: print('%-9s' % k, dict(sorted(fails[k].items())))
    for (k, r), (v, log) in sorted(short.items(), key=str): print('  %-8s %s %s | %s' % (k, r, v, '; '.join(log)))
if __name__ == '__main__': main()
