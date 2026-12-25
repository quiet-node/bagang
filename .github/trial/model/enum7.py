"""Every short history of #412, all rules at once. usage: enum2.py <depth> one|side 1|2 <budget s> <part> <parts> [rules]
one: a bank is connected again only when no connection is live; side: while one is live, one of the two then has no bank name
until the named one is removed (the unique index on the named bank). Accounts move only between feeds of the named bank."""
import os, sys, time, itertools, json
from collections import Counter
from world import World
from cases412 import O
MAXP = 2
CONNS = 2
import os
SWAP = int(os.environ.get('SWAP', 0))
REID = bool(os.environ.get('REID'))
CONNS = int(os.environ.get('CONNS', 2))

MANY, MOVE = (int(os.environ.get(k, 1)) for k in ('MANY', 'MOVE'))
from engine import PEND, posted, REFUND, DAY
SIGN, DATE = (int(os.environ.get(k, 0)) for k in ('SIGN', 'DATE'))
import os
OLD = int(os.environ.get('OLD', 1))
PENDING, ANEW, CHANGE, BACK = [int(os.environ.get(k, d)) for k, d in (('PENDING', 1), ('ANEW', 0), ('CHANGE', 0), ('BACK', 0))]
def nameless(w, c): return c in w.unnamed
def remove(n, c):
    n.remove(c)
    if c not in n.unnamed:
        for d in n.live_conns():
            n.unnamed = n.unnamed - {d}
def same_bank(w, e, f, to):
    if f[0] in w.unnamed: return False
    return to is None or all(g[0] not in w.unnamed for g, h in e.hold.items() if to in h)

RETURN = int(os.environ.get('RETURN', 0))
def e_names(w, c): return {o for k, o in w.real if k == c}
def steps(w, side, conns):
    e = next(iter(w.eng.values())); live = w.live_conns()
    def after(f):
        if len(live) == 1:
            yield '', lambda n: (f(n), n.sync(live[0]))
        elif len(live) == 2:
            yield ' (both sync)', lambda n: (f(n), n.sync(live[0]), n.sync(live[1]))
            for c in live:
                yield ' (only %s syncs)' % c, lambda n, c=c: (f(n), n.sync(c))
    listed = {r for c in live for r in w.lists[c]}
    k = len(w.names)
    if k < MAXP:
        for r in sorted(listed):
            x = 'pqrs'[k]
            for s, g in after(lambda n, x=x, r=r: n.names.__setitem__(x, (r, 100))):
                yield 'buy %s 100 in %s%s' % (x, r, s), g
            if PENDING:
                for s, g in after(lambda n, x=x, r=r: n.names.__setitem__(x, (r, 100 + PEND))):
                    yield 'buy %s pending 100 in %s%s' % (x, r, s), g
            if SIGN:
                for code, word in ((REFUND + 100, 'refund'), (REFUND + 100 + PEND, 'refund pending')):
                    for s, g in after(lambda n, x=x, r=r, code=code: n.names.__setitem__(x, (r, code))):
                        yield '%s %s 100 in %s%s' % (word, x, r, s), g
    if OLD:
        for x in [x for x, (r, m) in w.names.items() if r in listed and m]:
            old = sorted((o, d) for d, o in w.owner.items() if d.split('.')[-1] == x and w.sent[d] is not None and o[0] in live and o not in w.lists[o[0]].values())
            if old:
                for rev in (0, 1):
                    def g4(n, x=x, old=old, rev=rev):
                        n.names[x] = (n.names[x][0], None); n.stale = tuple(old[::-1] if rev else old); n.order = () if rev else tuple(n.order)
                        for c in sorted({o[0] for o, _ in old}): n.sync(c)
                    yield 'cancel %s under all its names%s' % (x, ', last first' if rev else ''), g4
                def g5(n, x=x, old=old):
                    n.names[x] = (n.names[x][0], None); [n.sync(c) for c in sorted({o[0] for o, _ in old})]
                    n.stale = tuple(old); [n.sync(c) for c in sorted({o[0] for o, _ in old})]
                yield 'cancel %s under all its names, the old ones one update later' % x, g5
    for x, (r, amt) in w.names.items():
        if DATE and amt is not None and r in listed:
            other = amt + DAY * (-1 if amt // DAY % 4 % 2 else 1)
            for new, word in ((other, 'another day for'),) + (((other - PEND, 'posts another day'),) if amt >= PEND else ()):
                for s, g in after(lambda n, x=x, r=r, new=new: n.names.__setitem__(x, (r, new))):
                    yield '%s %s%s' % (word, x, s), g
        if BACK and amt is None and r in listed:
            for new, word in ((100, 'sent again'), (100 + PEND, 'sent again as pending')):
                for s, g in after(lambda n, x=x, r=r, new=new: (n.names.__setitem__(x, (r, new)), setattr(n, 'odd', n.odd - {x}))):
                    yield '%s %s%s' % (word, x, s), g
        if amt is None or r not in listed: continue
        if BACK:
            for s, g in after(lambda n, x=x, r=r: (n.names.__setitem__(x, (r, None)), setattr(n, 'odd', n.odd | {x}))):
                yield 'removed and sent in one update %s%s' % (x, s), g
        for new, word in ((109 - amt, 'change'), (None, 'cancel'), (amt + PEND, 'pending again'), (amt - PEND, 'posts'), (amt - PEND, 'posts anew'), (109, 'posts anew with a tip')):
            if new is not None and (word == 'change' and (not CHANGE or amt >= PEND) or word == 'pending again' and amt >= PEND or word[:5] == 'posts' and amt < PEND or word[:10] == 'posts anew' and (not ANEW or w.ver.get(x, 0))): continue
            for s, g in after(lambda n, x=x, r=r, new=new: (n.names.__setitem__(x, (r, new)), word[:10] == 'posts anew' and n.ver.__setitem__(x, 1))):
                yield '%s %s%s%s' % (word, x, ' to %d' % new if word == 'change' else '', s), g
        if REID and w.ver.get(x, 0) < 1:
            for s, g in after(lambda n, x=x: n.ver.__setitem__(x, 1)):
                yield 'new identifier for %s%s' % (x, s), g
    there = [x for x, (r, a) in w.names.items() if a is not None and r in listed]
    if MANY:
        for ps in [p for n in (2, 3) for p in itertools.permutations(there, n)]:
            def many(n, ps=ps):
                n.order = ps
                for x in ps: n.names[x] = (n.names[x][0], None)
            for s, g in after(many):
                yield 'cancel %s in one sync%s' % (' then '.join(ps), s), g
    if MOVE:
        for x in there:
            for to in sorted(listed):
                if to != w.names[x][0] and any({to, w.names[x][0]} <= set(w.lists[c]) for c in live):
                    for s, g in after(lambda n, x=x, to=to: n.move(x, to)):
                        yield 'move %s to %s%s' % (x, to, s), g
    if len(live) == 2:
        for c in live:
            r, s = w.pending(c)
            if r or s: yield 'sync %s' % c, lambda n, c=c: n.sync(c)
    for c in live:
        yield 'remove %s' % c, lambda n, c=c: remove(n, c)
    if len(w.lists) < conns and (not live or side):
        c = str(len(w.lists) + 1)
        free = [i for i in range(len(e.acc)) if not e.reported(i)]
        for lst in ({'X': 'Q' + c}, {'Y': 'R' + c}, {'X': 'Q' + c, 'Y': 'R' + c}):
            if 'Y' in lst and not w.two and len(lst) == 2 and MAXP < 2: continue
            fs = list(lst.values())
            for m in itertools.product([None] + free, repeat=len(fs)):
                if len(fs) == 2 and m[0] is not None and m[0] == m[1]: continue
                mp = dict(zip(fs, m))
                for late in ([None] if not live else [c] + live):
                    def g(n, lst=lst, mp=mp, late=late):
                        if late: n.unnamed = n.unnamed | {late}
                        n.connect(c, lst, mp); n.sync(c)
                    yield 'connect %s listing %s, %s%s' % (c, lst, mp, ' (%s without bank name)' % late if late else ''), g
    if SWAP:
        for c in live:
            for real, (_, f) in sorted(w.lists[c].items()):
                if not e.named((c, f)) or sum(x.startswith('replace') for x in w.log) >= SWAP: continue
                new = f + 'n'
                def g(n, c=c, real=real, new=new):
                    n.replace(c, real, new); n.sync(c)
                yield 'replace %s by %s' % (f, new), g
                if RETURN:
                    def g0(n, c=c, real=real, old=(c, f), new=new):
                        n.replace(c, real, new)
                        for x in n.names:
                            if n.owner.get(n.idn.get((old, x), old[1] + '.' + x)) == old: n.idn[((c, new), x)] = n.idn.get((old, x), old[1] + '.' + x)
                        n.sync(c)
                    if any(o == (c, f) for o in w.owner.values()) and new not in e_names(w, c): yield 'replace %s by %s, keeps the identifiers' % (f, new), g0
                    for o in sorted(o for (k, o), r in w.real.items() if k == c and r == real and o not in (f, new)) if RETURN == 2 else ():
                        if e.hold[(c, o)][-1] == e.account_of((c, f)):
                            def gb(n, c=c, real=real, o=o):
                                n.replace(c, real, o); n.sync(c)
                            yield 'replace %s by %s' % (f, o), gb
                if MANY and any(o == (c, f) and w.sent[d] is not None for d, o in w.owner.items()):
                    for rev in (0, 1):
                        def g2(n, c=c, real=real, new=new, rev=rev):
                            n.replace(c, real, new)
                            old = sorted((o, d) for d, o in n.owner.items() if o[0] == c and o not in n.lists[c].values() and n.sent[d] is not None)
                            n.stale = tuple(old[::-1] if rev else old); n.sync(c)
                        yield 'replace %s by %s, withdraws the old ones%s' % (f, new, ', last first' if rev else ''), g2
                        for x in [x for x, (r, m) in w.names.items() if r == real and m]:
                            def g3(n, x=x, g2=g2):
                                n.names[x] = (n.names[x][0], None); g2(n)
                            yield 'replace %s by %s, cancels %s, withdraws the old ones%s' % (f, new, x, ', last first' if rev else ''), g3
    for f in sorted(e.hold):
        for to in list(range(len(e.acc))) + [None]:
            if to is None and len(e.acc) >= 5: continue
            if e.can_correct(f, to) and same_bank(w, e, f, to):
                if TWICE and w.eng.get('base', e).twice(f, to): continue      # refused: a feed in the set was replaced twice or more, or came back
                def g(n, f=f, to=to):
                    for k, x in n.eng.items():
                        x.correct(f, to)
                yield 'correct %s to %s' % (f[1], 'new' if to is None else to), g

def verdict(e, exp):
    t = e.totals()
    for a in range(len(e.acc)):
        if exp.get(a, 0) is None: continue
        lo, up = exp.get(a, (0, 0))
        if t[a] < lo: return 'below', a, t[a], lo
        if t[a] > up: return 'above', a, t[a], up

TWICE = int(os.environ.get('TWICE', '0'))
def main():
    depth, side, two, budget, part, parts = int(sys.argv[1]), sys.argv[2] == 'side', sys.argv[3] == '2', float(sys.argv[4]), int(sys.argv[5]), int(sys.argv[6])
    rules = sys.argv[7].split(',') if len(sys.argv) > 7 else list(O)
    cnt, fails, short = Counter(), {k: Counter() for k in rules}, {}
    t0 = time.time(); seen = set(); top = [0]
    def key(w):
        return None
    def note(k, what, v, w):
        fails[k][what] += 1
        q = (k, what, '')
        if q not in short or len(short[q][1]) > len(w.log): short[q] = (v, w.log[:])
    def dfs(w, d, bad, level):
        cnt['histories'] += 1
        e = w.eng[rules[1]]; live = w.listed_now()
        hold = {f: h[-1] for f, h in e.hold.items()}
        exp = w.told(hold)
        tot = {k: w.eng[k].totals() for k in rules}
        corr = any(x.startswith('correct') for x in w.log); sw = 'replaced, ' if any(x.startswith('replace') for x in w.log) else 'today, '
        cnt[sw + ('corrected' if corr else 'not corrected')] += 1
        if corr and 'narrow_own' in rules and 'simple' in rules:
            x, y = (sum(tot[k].values()) if isinstance(tot[k], dict) else sum(tot[k]) for k in ('simple', 'narrow_own'))
            if x != y: note('simple', sw + 'SUM %s form 4' % ('BELOW' if x < y else 'above'), (x, y), w)
            if x != y and os.environ.get('LIST'): print('DIFF simple %d form4 %d real %d told %s hold %s | %s' % (x, y, sum(m for r, m in w.names.values() if m), exp, hold, '; '.join(w.log)))
        up2date = not any(any(w.pending(c)) for c in w.live_conns())
        seenreal = {r for c in w.live_conns() for r in w.lists[c]}
        if up2date and seenreal >= {r for r, m in w.names.values() if m}:
            true = sum(m for r, m in w.names.values() if m)
            for k in rules:
                if corr and k == 'main': continue
                got = sum(tot[k].values()) if isinstance(tot[k], dict) else sum(tot[k])
                if got != true: note(k, sw + ('corrected' if corr else 'as synced') + ', SUM %s real' % ('BELOW' if got < true else 'above'), (got, true), w)
        reals_of = {}
        for f, h in hold.items(): reals_of.setdefault(h, set()).add(w.real[f])
        if up2date and not any('(only' in x for x in w.log) and all(len(r) == 1 for r in reals_of.values()):
            true = sum(m for r, m in w.names.values() if m)
            for k in rules:
                if corr and k == 'main': continue
                got = sum(tot[k].values())
                if got < true: note(k, sw + 'answers right, SUM BELOW real', (got, true), w)
        for a in range(len(e.acc)):
            reals = {w.real[f] for f, h in hold.items() if h == a}
            on = [f for f, h in hold.items() if h == a and f in live]
            truth = None
            if len(reals) == 1 and on and not any(any(w.pending(f[0])) for f in on):
                truth = sum(m for q, m in w.names.values() if q in reals and m)
            lo, up = exp.get(a, (0, 0))
            if corr and 'simple' in rules and 'narrow_own' in rules:
                x, y = tot['simple'][a], tot['narrow_own'][a]
                if x != y:
                    r = [lo <= v <= up and (truth is None or v == truth) for v in (x, y)]
                    note('simple', sw + 'differs from form 4, ' + {(True, False): 'simple right', (False, True): 'FORM 4 RIGHT', (True, True): 'both allowed', (False, False): 'both wrong'}[tuple(r)], (a, x, y, truth, (lo, up)), w)
            for k in rules:
                if corr and k == 'main': continue
                t = tot[k][a]
                if not corr and t != tot['main'][a]: note(k, sw + 'differs from main', (a, t, tot['main'][a]), w)
                if truth is not None and t != truth: note(k, sw + ('BELOW' if t < truth else 'above') + ' the real purchases', (a, t, truth), w)
                if not lo <= t <= up: note(k, sw + ('BELOW' if t < lo else 'above') + ' what the messages allow', (a, t, (lo, up)), w)
                elif lo != up: note(k, sw + 'open range ' + ('low' if t == lo else 'high' if t == up else 'middle'), (a, t, (lo, up)), w)
        if d == 0: return
        for label, f in steps(w, side, CONNS):
            if level == 1:
                top[0] += 1
                if top[0] % parts != part: continue
            n = w.clone(); n.two, n.unnamed = w.two, w.unnamed
            n.log.append(label); f(n)
            dfs(n, d - 1, bad, level + 1)
    lst = {'X': 'P1', 'Y': 'P2'} if two else {'X': 'P1'}
    if os.environ.get('START') == 'Z': lst = {'Z': 'P1'}
    w = World({k: O[k] for k in rules}); w.two, w.unnamed = two, frozenset()
    w.connect('1', lst, {f: None for f in lst.values()}); w.log.append('connect 1 listing %s' % lst)
    dfs(w, depth, frozenset(), 0)
    print(json.dumps({'args': sys.argv[1:4], 'part': part, 'sec': round(time.time() - t0), 'count': cnt}))
    for k in rules: print('%-14s' % k, dict(fails[k]))
    for (k, r, c), (v, log) in sorted(short.items(), key=str): print('  %-10s %s %s | %s' % (k, r, v, '; '.join(log)))
main()

MAXREP = int(os.environ.get('MAXREP', '99'))     # at most so many replacements of one bank account's identifier
NOCORR = int(os.environ.get('NOCORR', '0'))      # no correction at all: plain syncs
RIGHT = int(os.environ.get('RIGHT', '0'))        # the owner answers every question right
def _pure(w, f):
    n = w.clone(); f(n); m = {}
    for g, h in next(iter(n.eng.values())).hold.items(): m.setdefault(h[-1], set()).add(n.real[g])
    return all(len(r) == 1 for r in m.values())
if MAXREP < 99 or NOCORR or RIGHT:
    _steps = steps
    def steps(w, *a, **k):
        for l, f in _steps(w, *a, **k):
            if NOCORR and l.startswith('correct '): continue
            if l.startswith('replace ') and l.split(' ')[1].count('n') >= MAXREP: continue
            if RIGHT and l.startswith(('connect ', 'replace ', 'correct ')) and not _pure(w, f): continue
            yield l, f
