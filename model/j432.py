"""#432: which rule keeps two purchases of one removed connection apart when a new connection moves one of them.
usage: JOIN=2 j432.py rnd <seed> <seconds> <length> | set <file>      (PART=1: the bank sends only part of its news in about half of the updates)
reported = the real purchases, each once: the last connection that spoke of one decides, with the last amount it sent, or none when it withdrew it.
Rules: main; base (the rule of #375); join1 (a removed connection is one source); join2 (the same, but two names of one purchase stay one, by the age of the feeds); join3 (one purchase only when one stored transaction had a link of each)."""
import sys, os, collections, itertools, run4 as r, cov_chk as c
from engine import PEND
if os.environ.get('PART'):
    a, sys.argv = sys.argv, ['cback2.py', '0', '0', '4']; import cback2; sys.argv = a
NAMES = ('main', 'base', 'join1', 'join2', 'join3'); start = c.start
def begin(st):
    w = start(st)
    for n in NAMES[2:]:
        w.eng[n] = w.eng['base'].clone(); w.eng[n].o = frozenset(w.eng['base'].o - {'join1', 'join2', 'join3'} | {n})
    w.eng['base'].o = frozenset(w.eng['base'].o - {'join1', 'join2', 'join3'})
    return w
c.start = begin
def reported(w):
    by = collections.defaultdict(dict)
    for i, (t, f, d, a) in enumerate(w.msgs):
        x = d.split('.')[-1].rstrip("'"); by[x].setdefault(f[0], {})[d] = (i, a)
    R = 0
    for x, conns in by.items():
        c_ = max(conns, key=lambda k: list(w.lists).index(k)); live = [v for v in conns[c_].values() if v[1] is not None]; last = max(conns[c_].values())
        if live and last[1] is None: return None      # one name withdrawn, another one not: nobody can say
        if live: R += last[1]
    return R
seen, C, short = set(), collections.Counter(), {}
if __name__ == '__main__':
    for w in (r.walks(*map(int, sys.argv[2:5])) if sys.argv[1] == 'rnd' else r.named(sys.argv[2])):
        k = '; '.join(w.log)
        if k in seen: continue
        seen.add(k); C['distinct'] += 1
        if 'pending' in k or any(a is not None and abs(a) >= PEND // 2 for _, _, _, a in w.msgs): C['pending, date or refund: not judged'] += 1; continue
        if any(l.startswith('correct') for l in w.log): C['correction: not judged'] += 1; continue
        R = reported(w); g = ('replaced' if 'replace ' in k else 'no replacement') + (', a bank removed' if any(x not in w.live_conns() for x in w.lists) else '') + (', a wrong answer' if 'WRONG' in k else '')
        if R is None: C['one name withdrawn, another not: not judged'] += 1; continue
        C[g + ': judged'] += 1; T = {n: sum(w.eng[n].totals().values()) for n in NAMES}; V = {n: 'low' if T[n] < R else 'high' if T[n] > R else 'right' for n in NAMES}
        for n in NAMES: C['%s: %s %s' % (g, n, V[n])] += 1
        for n in NAMES[2:]:
            C[n + ' acted'] += bool({'join', 'join settle', 'join picked'} & w.eng[n].acted); C[n + ' FORCED'] += 'join FORCED' in w.eng[n].acted
            if T[n] != T['base']:
                s = '%s: %s %s, base %s' % (g, n, V[n], V['base']); C['DIFFERENT ' + s] += 1
                if s not in short or len(k) < len(short[s][0]): short[s] = (k, 'reported', R, {m: dict(+w.eng[m].totals()) for m in NAMES})
    for k, v in sorted(C.items()): print(v, k)
    for s, x in sorted(short.items()): print('SHORTEST', s, '|', *x)
