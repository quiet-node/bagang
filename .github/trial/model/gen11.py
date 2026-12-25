"""Random histories without a replaced identifier, with corrections, moves and files, and the model's total of every account after every step, for a replay against the real engine.
Every total is also held against both checkers. usage: gen11.py <seed> <out> <histories> <seconds> <length>"""
import os, sys, random, itertools
sys.argv, args = [sys.argv[0]], sys.argv[1:]
import types
enum8 = types.ModuleType('enum7'); exec(open('enum7.py').read().replace('\nmain()', '\n'), enum8.__dict__)
from collections import Counter
from engine import E
from world import World
from plain import plain
import check2
from cases412 import O
from engine import PEND, posted, show, cents
WORD = os.environ.get('WORD', 'pending')      # what a history must hold to be taken
def twice(f, d, a):
    """An earlier copy of the same identifier in the same update: the last one counts."""
    if not TWICE or dup.random() > .4: return ''
    STAT['twice'] += 1
    return '%s/%s/%s ' % (f[1], d, dup.choice(['9', '100?', '250']))
TWICE = int(os.environ.get('TWICE', 0)); dup = random.Random(77); STAT = Counter()
class Rec(E):
    ops = (); was = {}
    def clone(self):
        n = E.clone(self); n.__class__ = Rec; n.ops = self.ops; n.was = self.was; return n
    def say(self, *w): self.ops += (' '.join(map(str, w)),)
    def state(self):
        pass
    def sync(self, conn, rem, snt):
        E.sync(self, conn, rem, snt)
        self.say('sync', conn, *(['-' + d for d in rem] + [twice(f, d, a) + '%s/%s/%s%s' % (f[1], d, show(a), '~' + d[:-1] if d.endswith("'") and d[:-1] in rem and self.was.get(d[:-1], 0) >= PEND else '') for f, d, a in snt])); self.was = {**self.was, **{d: a for f, d, a in snt}}; self.state()
    def remove(self, conn):
        E.remove(self, conn); self.say('remove', conn)
    def replace(self, old, new):
        a = self.account_of(old); E.replace(self, old, new); self.say('open', a, new[0], new[1]); self.state()
    def can_correct(self, feed, to):
        """A file's link keeps its transaction in its account, which this model does not know: whether another source reported in the account of a lone feed cannot be told in a history with a file elsewhere."""
        h = self.hold[feed][-1]; files = {x.split()[1] for x in self.ops if x.startswith('import ')}
        if to is None and files and str(h) not in files and all(o == feed or x[-1] != h for o, x in self.hold.items()): return False
        return E.can_correct(self, feed, to)
    def already_new(self):
        """The feeds that are alone in an account in which no other source, a file included, ever reported: the answer "new" changes nothing there and adds no account."""
        files = {x.split()[1] for x in self.ops if x.startswith('import ')}
        return [f for f, x in sorted(self.hold.items()) if str(x[-1]) not in files and all(o == f or y[-1] != x[-1] for o, y in self.hold.items())
                and not any(self.tx[l[0]][0] == x[-1] and l[2] != f for l in self.links)]
    def correct(self, feed, to):
        frm = self.hold[feed][-1]; r = E.correct(self, feed, to)
        self.say('correct', feed[0], feed[1], frm, 'new' if to is None else to); self.state(); return r
class W(World):
    def clone(self):
        n = World.clone(self); n.__class__ = W; n.two, n.unnamed, n.files, n.ops = self.two, self.unnamed, self.files, self.ops; return n
    def connect(self, conn, listed, mapping):
        r = self.eng['closed']; r.say('connection', conn)
        for f in listed.values():
            a = mapping[f]
            r.say(*(['new', conn, f] if a is None else ['open', a, conn, f]))
        World.connect(self, conn, listed, mapping); self.ops += (('connect', conn, tuple(listed.values())),); self.right()
    files = (); ops = ()
    def right(self):
        r = self.eng['closed']; b = {}; t = []
        for x, (a, m) in enumerate(r.tx):
            if r.counted(x) and posted(m): b.setdefault(a, Counter())[m] += 1
        for a in range(len(r.acc)):
            c = b.get(a, Counter()); c[100] = max([c[100]] + [n for q, n in self.files if q == a]); t.append(sum(cents(m) * n for m, n in c.items()))
        r.say('=', *t)
    def sync(self, c):
        rem, snt = self.pending(c)
        if rem or snt: self.ops += (('sync', c, tuple(d for _, d, _ in rem), tuple((f, d, a) for f, d, _, a in snt)),)
        World.sync(self, c, rem, snt); self.right()
    def remove(self, c):
        World.remove(self, c); self.ops += (('remove', c),); self.right()
    def bring(self, a, n):
        self.files += ((a, n),); self.eng['closed'].say('import', a, *['100'] * n); self.right()
rules = ['closed']
rnd = random.Random(int(args[0])); out = []; stat = Counter()
kinds = [(side, two, conns, swap, reid) for side in (0, 1) for two in (0, 1, 2) for conns in (1, 2, 3) for swap in (0,) for reid in (0,)]
enum8.MAXP = 3
def later(r, c):
    """The bank of `c` was never named so far: takes back its `name`. False when a correction already used it."""
    o = list(r.ops); k = 'name %s' % c
    if k not in o: return True
    i = o.index(k)
    if any(x.startswith('correct') for x in o[i:]): return False
    del o[i]; r.ops = tuple(o); return True
def reach(ops):
    """At most one connection that is not removed bears the name of the bank."""
    named = set()
    for o in ops:
        if o.startswith('name '): named.add(o.split()[1])
        if o.startswith('remove '): named.discard(o.split()[1])
        if len(named) > 1: return False
    return True

bad = []; LEN = int(args[4])
def low(w):
    """What one of the two checkers calls too low in the totals of the model."""
    e = w.eng['closed']; hold = {f: h[-1] for f, h in e.hold.items()}; t = e.totals(); out = []; have = {a: t[a] for a in range(len(e.acc))}
    for a, (lo, up) in w.told(hold).items():
        if have[a] < lo: out.append(('messages', a, have[a], lo))
    out += [('second',) + tuple(x) for x in check2.check(plain(w), have)]
    return out
def walk(kind):
    side, two, enum8.CONNS, enum8.SWAP, enum8.REID = kind
    w = W({k: O[k] for k in rules}); w.eng['closed'] = Rec(O['closed']); w.two, w.unnamed = two, frozenset()
    lst = {'X': 'P1', 'Y': 'P2', 'Z': 'P3'} if two == 2 else {'X': 'P1', 'Y': 'P2'} if two else {'X': 'P1'}
    w.connect('1', lst, {f: None for f in lst.values()}); w.eng['closed'].say('name', '1')
    for _ in range(rnd.randint(4, LEN)):
        if FILES and rnd.random() < .22 and len(w.files) < 3:
            a, n = rnd.randrange(len(w.eng['closed'].acc)), rnd.randint(1, 2)
            w = w.clone(); w.log.append('file with %d x 100 into account %d' % (n, a)); w.bring(a, n); continue
        if rnd.random() < .12:
            lone = w.eng['closed'].already_new()
            if lone:
                x = rnd.choice(lone); w = w.clone(); w.log.append('correct %s to new, which changes nothing' % x[1])
                w.eng['closed'].say('correct', x[0], x[1], w.eng['closed'].hold[x][-1], 'new'); w.right(); STAT['new that changes nothing'] += 1; continue
        groups = {}
        for i, st in enumerate(enum8.steps(w, side, enum8.CONNS)):
            groups.setdefault(st[0].split()[0], []).append(i)
        if not groups: break
        pick = rnd.choice(groups[rnd.choice(sorted(groups))])
        label, f = next(itertools.islice(enum8.steps(w, side, enum8.CONNS), pick, None))
        n = w.clone(); r = n.eng['closed']; before = n.unnamed; n.log.append(label); f(n)
        if not all([later(r, c) for c in sorted(n.unnamed - before)]): continue
        for c in sorted((before - n.unnamed) | (set(n.lists) - set(w.lists) - n.unnamed)): r.say('name', c)
        w = n; STAT['step'] += 1
        if not n.files: bad.extend((n.log, x) for x in low(n))
    return w
seen = set(); import time; end = time.time() + float(args[3]); i = 0
while time.time() < end and len(out) < int(args[2]):
    FILES = i % 3 == 0; w = walk(kinds[i % len(kinds)]); i += 1; ops = w.eng['closed'].ops; L = w.log
    if ops in seen or not reach(ops) or not any(o.startswith('sync') for o in ops): continue
    seen.add(ops); has = lambda *k: any(x.startswith(k) for x in L)
    f = {'a file': bool(w.files), 'a removed bank': has('remove '), 'a correction': has('correct'), 'a move': has('move'), 'two corrections': sum(x.startswith('correct') for x in L) > 1, 'one identifier withdrawn under two accounts': bool(w.eng['closed'].merged), 'a replaced identifier': has('replace')}
    f['removed bank, move and correction'] = f['a removed bank'] and f['a move'] and f['a correction']; f['all with a file'] = f['removed bank, move and correction'] and f['a file']
    stat.update(k for k, v in f.items() if v)
    out.append('# %d %s\n%s\n' % (len(out), '; '.join(L), '\n'.join(ops).replace("'", 'n')))
open(args[1], 'w').write('\n'.join(out)); print('distinct histories', len(out), 'of', i, dict(stat), 'model too low:', len(bad), bad[:2])
