"""Plays a file of histories in the hand-over format on the model and holds each '=' line against the bank's messages.
usage: playfile.py <file> [trace]   prints one line per '=' that is outside what the messages allow, differs from the model, or cannot be played"""
import os, sys, re
from collections import Counter
import cov_chk as c, check2
from engine import posted, cents, PEND, DAY, REFUND, Refused
O = c.O
def code(s):
    m = re.fullmatch(r'(-?)(\d+)(\?)?(?:@(\d+))?(~.*)?', s); assert m, s
    return int(m[2]) + (REFUND if m[1] else 0) + (DAY * int(m[4]) if m[4] else 0) + (PEND if m[3] else 0)
class P(c.W):
    def __init__(self):
        c.World.__init__(self, {'main': O['main'], 'base': O['ref']}); self.two, self.unnamed = True, frozenset(); self.files = []; self.k = 0; self.seen2 = []
    def flush(self, conn, group):
        if conn in self.lists: return [self.name_again(conn, f, a) for f, a in group]
        lst = {}
        for f, a in group: self.k += 1; lst['r%d' % self.k] = f
        self.seen2.append(['connect', conn, [[f, r] for r, f in lst.items()]])
        c.World.connect(self, conn, lst, dict(group))
    def name_again(self, conn, f, a):
        e = next(iter(self.eng.values())); cur = e.acc[a][0] if a is not None else None
        at = [r for r, g in self.lists[conn].items() if g == cur]
        if at:
            self.seen2.append(['replace', conn, cur[1], f]); return c.World.replace(self, conn, at[0], f)
        if a is not None: raise AssertionError('an open account gets a second feed later')
        self.k += 1; self.lists[conn]['r%d' % self.k] = (conn, f); self.real[(conn, f)] = 'r%d' % self.k      # the bank lists one more account
        for e in self.eng.values(): e.begin('connect'); e.new_account((conn, f)); e.finish()
        self.note_beside()
    def line(self, t):
        op, conn = t[0], t[1] if len(t) > 1 else None
        if op == 'sync':
            rem, snt = [], []
            for x in t[2:]:
                if x[0] == '-': rem.append((self.owner.get(x[1:]), x[1:], x[1:]))
                else:
                    f, d, a = re.match(r'([^/]+)/(.+)/([^/]+)$', x).groups(); snt.append(((conn, f), d, d, code(a)))
            self.seen2.append(['sync', conn, [[d, d] for f, d, _ in rem if f], [[f[1], d, d, a] for f, d, _, a in snt]])
            c.World.sync(self, conn, [r for r in rem if r[0]], snt)
        elif op == 'remove': self.seen2.append(['remove', conn]); c.World.remove(self, conn)
        elif op == 'correct':
            self.split(); to = None if t[4] == 'new' else int(t[4])
            if not next(iter(self.eng.values())).can_correct((conn, t[2]), to): raise Refused('correct')
            for e in self.eng.values(): e.correct((conn, t[2]), to)
        elif op == 'import': self.files.append((int(t[1]), Counter(code(x) for x in t[2:])))
        elif op == 'name': pass
        else: raise AssertionError(t)
    def second(self, totals):
        """What the second checker finds too low (no real purchases are known here: only what the live feeds say)."""
        e = next(iter(self.eng.values())); ids = {d for _, _, d, _ in self.msgs}
        return check2.check({'events': self.seen2, 'answers': [[f[0], f[1], h[-1]] for f, h in e.hold.items()], 'real': {d: [None, None] for d in ids}, 'accounts': len(e.acc)}, totals)
    def bounds(self):
        e = next(iter(self.eng.values())); lim = self.told({f: h[-1] for f, h in e.hold.items()}); out = []
        for a in range(len(e.acc)):
            lo, up = lim.get(a, (0, 0)); f = Counter(); b0 = sum(cents(m) * n for m, n in self.bag.get(a, {}).items()); lo, up = b0, b0 + (up - lo) % DAY
            for b, n in self.files:
                if b == a: f |= n
            out.append((lo, up) if not f else (max(lo, sum(cents(m) * n for m, n in (Counter(self.bag.get(a, {})) | f).items())), up + sum(cents(m) * n for m, n in f.items())))
        return out
def histories(path):
    head, body = '', []
    for l in open(path):
        l = l.strip()
        if l.startswith('#') and body and not body[-1][0].startswith('connection'):
            yield head, body; head, body = '', []
        if l.startswith('#'): head = head or l
        elif l: body.append(l.split())
    if body: yield head, body
def play(body):
    w, group, conn = P(), [], None
    for i, t in enumerate(body):
        if t[0] == 'connection': conn = t[1]; continue
        if t[0] == 'new': group.append((t[2], None)); conn = t[1]
        elif t[0] == 'open': group.append((t[3], int(t[1]))); conn = t[2]
        if group and (i + 1 == len(body) or body[i + 1][0] not in ('new', 'open')): w.flush(conn, group); group = []
        if t[0] in ('new', 'open'): continue
        if t[0] == '=': yield i, t, w
        else: w.line(t)
def back(body):
    seen, conn = {}, None      # feeds in the order the accounts named them: one that comes again after another
    for t in body:
        f = (t[1], t[2]) if t[0] == 'new' else (t[2], t[3]) if t[0] == 'open' else None
        if f and f in seen: return True
        if f: seen[f] = 1
    return False
def main():
    stat, trace = Counter(), len(sys.argv) > 2
    for n, (head, body) in enumerate(histories(sys.argv[1])):
        try:
            for i, t, w in play(body):
                want = [int(x) for x in t[1:]]; lim = w.bounds(); k = 'closed' if 'closed' in w.eng else 'base'
                have = [sum(cents(m) for i, (b, m) in enumerate(w.eng[k].tx) if b == a and w.eng[k].counted(i) and posted(m)) for a in range(len(lim))]; stat['lines'] += 1
                off = len(want) != len(lim) or any(not lo <= x <= up for x, (lo, up) in zip(want, lim))
                two = w.second(w.eng[k].totals()) if not w.files else []; stat['second checker: too low'] += bool(two); stat['outside the messages'] += off; stat['a range'] += any(lo != up for lo, up in lim)
                dif = not w.files and want != have; stat['model differs'] += dif
                if trace: print(' ', *body[i - 1], '| main' if k == 'base' else '| main -', [w.eng['main'].totals()[a] for a in range(len(lim))] if k == 'base' else '', '| rule', have, '| second', two, '| messages', lim)
                elif off or dif or two: print('SECOND %s' % two if two else '', n, 'line', i, 'BACK' if back(body[:i]) else '', '%s %s' % ('OUTSIDE' if off else 'inside', 'MODEL DIFFERS' if dif else ''), '| file', want, '| model', have, '| messages', lim, '|', ' '.join(body[i - 1]), '|', head[:200])
        except Refused: stat['refused'] += 1
        except (AssertionError, KeyError, IndexError, TypeError) as e: stat['not playable'] += 1; print(n, 'NOT PLAYABLE', type(e).__name__, str(e)[:80], '|', head[:120])
    print(dict(stat))
if __name__ == '__main__': main()
