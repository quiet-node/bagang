"""The second judge: it adds up the real purchases, which the judge by the messages cannot do. The same histories as run4.py makes from the same seed and settings.
usage: JOIN=2 judge2.py rnd <seed> <seconds> <length> | set <file> | same <seed> <count> <length> (the first histories with and without the extra rules must be the same)
A real purchase counts once, with the amount a live connection sends for it now; when no live connection ever spoke of it, with the last word of the newest removed one that did.
Only the sum of all accounts is judged, and only until the first correction. Rules: main (the engine of main as it is), main+w (with the repair of withdrawals, the column `main` of the long runs), base (the rule of #375), and base with join1, join2 or join3 (#432).
SHAPE = a removed connection reported two or more purchases of one amount and date when it was removed."""
import sys, os, collections, itertools, run4 as r, cov_chk as c
from engine import PEND
if os.environ.get('PART'):      # PART=1: the bank sends only part of its news in about half of the updates, and a new connection may have a short past
    a, sys.argv = sys.argv, ['cback2.py', '0', '0', '4']; import cback2; sys.argv = a
JOINS = ('join1', 'join2', 'join3'); NAMES = ('main', 'main+w', 'base') + JOINS; KEY = {'main': 'real main', 'main+w': 'main'}; start = c.start
def begin(st):
    w = start(st); w.eng['base'].o = frozenset(w.eng['base'].o - set(JOINS))
    for n in JOINS: w.eng[n] = w.eng['base'].clone(); w.eng[n].o = w.eng['base'].o | {n}
    w.eng['real main'] = w.eng['main'].clone(); w.eng['real main'].o = w.eng['main'].o | {'x-along'}
    return w
def words(w):
    """purchase -> connection -> identifier -> (when, amount or None)"""
    by = collections.defaultdict(dict)
    for i, (t, f, d, a) in enumerate(w.msgs): by[d.split('.')[-1].rstrip("'")].setdefault(f[0], {})[d] = (i, a)
    return by
def real(w, by):
    live, order, R = set(w.live_conns()), list(w.lists), 0
    for conns in by.values():
        said = [c_ for c_ in conns if c_ in live] or [max(conns, key=order.index)]; vals = set()
        for c_ in said:
            now = [v for v in conns[c_].values() if v[1] is not None]; last = max(conns[c_].values())
            if now and last[1] is None: return None      # one name withdrawn, another one not
            vals.add(last[1] if now else 0)
        if len(vals) > 1: return None      # two live connections disagree
        R += vals.pop()
    return R
def shape(w, by):
    for c_ in set(w.lists) - set(w.live_conns()):
        n = collections.Counter(max(v for v in conns[c_].values() if v[1] is not None)[1] for conns in by.values() if c_ in conns and any(v[1] is not None for v in conns[c_].values()))
        if n and max(n.values()) > 1: return True
    return False
def limit(e, w, by):
    """The named limit: the amount of the purchases that a live connection has never sent and whose report one of its own other purchases stands on."""
    on, hid = collections.defaultdict(set), set()
    for l in e.links: on[l[0]].add((l[1], l[3].split('.')[-1].rstrip("'")))
    for s in on.values():
        for c_, x in s:
            if c_ in w.live_conns(): hid |= {y for _, y in s if y != x and c_ not in by[y]}
    return sum(max((v[1] for ids in by[y].values() for v in ids.values() if v[1] is not None), default=0) for y in hid)
def wrong(w):
    """Whether an answer put a bank account into the account of another one, or gave one bank account two accounts."""
    at = collections.defaultdict(set); of = collections.defaultdict(set)
    for f, h in w.eng['base'].hold.items(): at[h[-1]].add(w.real[f]); of[w.real[f]].add(h[-1])
    return any(len(x) > 1 for x in list(at.values()) + list(of.values()))
def main():
    seen, C, short = set(), collections.Counter(), {}
    for w in (r.walks(*map(int, sys.argv[2:5])) if sys.argv[1] == 'rnd' else r.named(sys.argv[2])):
        k = '; '.join(w.log)
        if k in seen: continue
        seen.add(k); C['distinct'] += 1; by = words(w); s = shape(w, by); C['SHAPE'] += s
        if any(l.startswith('correct') for l in w.log): C['not judged: a correction'] += 1; continue
        if any(a is not None and abs(a) >= PEND // 2 for _, _, _, a in w.msgs): C['not judged: pending, another date or a refund'] += 1; continue
        R = real(w, by)
        if R is None: C['not judged: the words of the bank do not agree'] += 1; continue
        bad = ' (after a wrong answer)' if wrong(w) else ''; C['judged' + bad] += 1; C['judged, SHAPE' + bad] += s; T = {n: sum(w.eng[KEY.get(n, n)].totals().values()) for n in NAMES}
        for n in NAMES:
            if T[n] == R: continue
            v = 'LOW' if T[n] < R else 'HIGH'; why = ''
            if v == 'LOW': why = ', #432' if s and T['join1'] > T[n] else ', the limit of equal purchases' if R - T[n] <= limit(w.eng[KEY.get(n, n)], w, by) else ', NOT NAMED'
            C['%s %s%s%s' % (n, v, why, bad)] += 1; x = '%s %s%s%s' % (n, v, why, bad)
            if x not in short or len(k) < len(short[x][0]): short[x] = (k, 'real', R, T)
        for n in JOINS:
            if T[n] != T['base']: C['%s against base%s: %s' % (n, bad, 'closer' if abs(T[n] - R) < abs(T['base'] - R) else 'farther, too high' if T[n] > R else 'farther, too low')] += 1
    for k, v in sorted(C.items()): print(v, k)
    for x, y in sorted(short.items()): print('SHORTEST', x, '|', *y)
def same(seed, count, length):
    got = []
    for begins in (start, begin): c.start = begins; got.append(['; '.join(w.log) for w in itertools.islice(r.walks(seed, 10 ** 6, length), count)])
    print('SAME HISTORIES' if got[0] == got[1] else 'DIFFERENT HISTORIES', len(got[0])); sys.exit(got[0] != got[1])
c.start = begin
if __name__ == '__main__': same(*map(int, sys.argv[2:5])) if sys.argv[1] == 'same' else main()
