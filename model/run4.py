"""The frozen rule against new seeds, with every wrong total put in a kind by this script, and a count of what the histories held.
usage: run4.py rnd <seed> <seconds> <length> | run4.py all <depth> <start> <part> <parts> | run4.py set <file>"""
import os, sys, json, time, random, itertools
from collections import Counter
os.environ.setdefault('SWAP', '2'); os.environ['ALL'] = '1'; os.environ['FOLLOW'] = '1'; os.environ.setdefault('PENDING', '0'); os.environ.setdefault('CHANGE', '1')
import cov_chk as c
from engine import posted, cents
T = c.T
def kinds(w):
    out = {}
    def has(*ws): return any(x.startswith(ws) for x in w.log)
    out['a replaced identifier'] = has('replace'); out['a move'] = has('move'); out['a removed bank'] = has('remove '); out['a correction'] = has('correct')
    out['all four'] = all(out.values())
    out['all four, and a purchase was reported'] = out['all four'] and any(v is not None for _, _, _, v in w.msgs)
    out['a purchase cancelled'] = any('cancel' in x for x in w.log); out['a purchase sent again after its withdrawal'] = has('sent again')
    out['withdrawn under old and new name at once'] = any('withdraws the old' in x or 'under all its names' in x for x in w.log)
    out['a pending purchase'] = any('pending' in x for x in w.log)
    e = next(iter(w.eng.values())); listed = w.listed_now(); again = Counter()
    for f, h in e.hold.items(): again[f] = sum(a == c != b for a, b, c in zip(h, h[1:], h[2:]))
    out['corrected there and back'] = any(again.values()); out['there and back twice'] = any(n > 1 for n in again.values())
    out['a replaced feed corrected there and back'] = any(n and f not in listed and e.conn[f[0]] is None for f, n in again.items())
    rep = [x.split()[1:4:2] for x in w.log if x.startswith('replace')]; rep = [(a, b.rstrip(',')) for a, b in rep]
    out['two replacements in a row'] = any(b == c for a, b in rep for c, _ in rep); out['three replacements in a row'] = any(b == c and d == g for a, b in rep for c, d in rep for g, _ in rep)
    out['a feed came back'] = any(b == a2 for i, (a, b) in enumerate(rep) for a2, _ in rep[:i]); out['identifiers kept by a replacement'] = has('replace') and any('keeps' in x for x in w.log)
    for x in w.eng.values():
        for m in x.merged: out['merged withdrawals: ' + m] = True
    return out
def kind(w, k, what, v):
    """The kind of a total that is too high: explained by the script or not at all."""
    es = next(iter(w.eng.values()))
    if 'BELOW' in what and k != 'right' and os.environ.get('REFUSE') == '1' and isinstance(v, tuple):
        on = [f for f, h in es.hold.items() if h[-1] == v[0]]
        if any(frozenset(p) in es.side for p in itertools.combinations(on, 2)): return 'C: two accounts the bank listed side by side were joined after one was replaced; the wide refusal of #375 ends it'
    if 'the replay' in what or 'full replay' in what:
        lo, up = w.told({f: h[-1] for f, h in es.hold.items()}).get(v[0], (0, 0))
        if lo <= v[1] <= up: return 'the messages allow %s' % ('both' if lo <= v[2] <= up else 'this total only')
        return kind(w, k, 'account above the messages', (v[0], v[1], (lo, up)))
    if 'nearer' in what: return 'better than the old sync'
    if k == 'main' and 'base' in w.eng and isinstance(v, tuple):
        lo, up = w.told({f: h[-1] for f, h in next(iter(w.eng.values())).hold.items()}).get(v[0], (0, 0))
        if lo <= w.eng['base'].totals().get(v[0], 0) <= up: return 'the old sync only; the new one is right'
    if 'WORSE' in what:
        lo, up = w.told({f: h[-1] for f, h in es.hold.items()}).get(v[0], (0, 0)); x = v[2].get(v[0], 0)
        return kind(w, k, 'account above the messages', (v[0], x, (lo, up))) if x > up else 'NOT EXPLAINED'
    if 'BELOW' in what or 'differs' in what or not isinstance(v, tuple): return 'NOT EXPLAINED'
    a, x, _ = v
    e = w.eng['closed'] if k == 'right' else w.eng[k]
    lo, up = w.told({f: h[-1] for f, h in es.hold.items()}).get(a, (0, 0))
    if x <= up: return 'A: inside what the feeds of this account last said; the bank told the end elsewhere or never' if what.endswith('the real purchases') else 'NOT EXPLAINED'
    # replaced: the bank went on listing accounts on this connection, and this identifier no more
    spoke = {}
    for u, fs in w.active.items():
        for f in fs: spoke[f] = max(u, spoke.get(f, 0)); spoke[f[0]] = max(u, spoke.get(f[0], 0))
    gone = {f for f in es.hold if f not in w.listed_now() and (f[0] in w.live_conns() or spoke.get(f, 0) < spoke.get(f[0], 0))}
    listed = w.listed_now(); last = {(f, d): m for _, f, d, m in w.msgs}; by = {}
    for _, f, d, _ in w.msgs: by.setdefault((f[0], d), set()).add(f)
    old = [(t, [l for l in e.links if l[0] == t and l[4] is None]) for t, (b, m) in enumerate(e.tx) if b == a and posted(m) and e.counted(t)]
    # only reports that no listed feed makes, each of an identifier whose last word is still an amount
    # a report its own feed took back later, because the purchase moved on under the same identifier, is no word any more
    old = [(t, [l for l in ls if posted(last.get((l[2], l[3])))]) for t, ls in old]
    old = [(t, ls) for t, ls in old if ls and all(l[2] not in listed for l in ls)]
    late = sum(e.tx[t][1] for t, ls in old if t in e.byold)
    if late and x - late <= up: return 'B: withdrawn under a replaced identifier, another ended report stays'
    left = sum(e.tx[t][1] for t, ls in old if any(l[2] in gone and any(len(by.get((m[1], m[3]), ())) > 1 for m in e.links if m[0] == t) for l in ls))
    if left and x - late - left <= up: return 'E: a purchase moved between accounts around a replacement, the bank never withdrew the old identifier'
    silent = sum(e.tx[t][1] for t, ls in old if any(l[2] in gone for l in ls))
    if k in ('base', 'main') and silent and x - silent <= up: return 'G: a replaced identifier the bank never withdrew, its successor is in this account'
    here = {f[0] for f, h in es.hold.items() if h[-1] == a and f in listed}
    away = sum(e.tx[t][1] for t, ls in old if any(l[2] in gone and l[2][0] not in here for l in ls))
    if away and x - late - left - away <= up: return 'F: a replaced identifier the bank never withdrew, its successor is in another account'
    if w.mixed_up({f: h[-1] for f, h in es.hold.items()}, a, x - up): return 'H: two equal purchases, and a removed connection of which nobody can say which one its report meant'
    if w.brought_back({f: h[-1] for f, h in es.hold.items()}, a, x - up): return 'I: sent again after a withdrawal, it brought back an old report that the next withdrawal under a replaced identifier, or the next move, leaves'
    if w.two_names({f: h[-1] for f, h in es.hold.items()}, a, x - up): return 'J: two identifiers one connection reported side by side are two purchases, and it never withdrew the old one'
    return 'NOT EXPLAINED'
def bought(w, a):
    """What the real accounts behind account `a` really hold: two purchases that look equal are two here, which the messages alone cannot tell."""
    es = next(iter(w.eng.values())); reals = {w.real[f] for f, h in es.hold.items() if h[-1] == a}
    return sum(m for r, m in w.names.values() if r in reals and posted(m))
def fits(got, want):
    """A hand count is one total, or the lowest and the highest one the bank's messages allow."""
    return all(lo <= got.get(a, 0) <= up for a in set(got) | set(want) for lo, up in [want.get(a, 0) if isinstance(want.get(a, 0), tuple) else (want.get(a, 0),) * 2])
def there(w):
    """The step that takes the last correction back."""
    last = [x for x in w.log if x.startswith('correct ')]
    if not last or getattr(w, 'frm', None) is None: return None
    return 'correct %s to %d' % (last[-1].split()[1], w.frm)
START = [x for x in os.environ.get('START', '').split('; ') if x]      # the steps every random history begins with
def walks(seed, seconds, length):
    rnd = random.Random(seed); end = time.time() + seconds; T.MAXP = 3
    while time.time() < end:
        T.PENDING, T.BACK = rnd.choice((0, 0, 1)), rnd.choice((0, 1))
        focus = T.RETURN and rnd.random() < .4      # few kinds of steps, so that long chains of replacements and corrections occur
        st = 'XYZ' if START else rnd.choice(['X', 'XY', 'XYZ', 'XYZ', 'Z']); T.CONNS = rnd.choice((1, 2, 2, 3)); w = c.start(st)
        for turn in range(rnd.randint(4, length)):
            groups = {}
            for i, (l, f) in enumerate(T.steps(w, True, T.CONNS)): groups.setdefault(l.split()[0], []).append(i)
            if focus: groups = {g: v for g, v in groups.items() if g in ('buy', 'replace', 'correct', 'cancel', 'move', 'sent', 'removed', 'change')} or groups
            if not groups: break
            back = there(w) if T.RETURN and rnd.random() < .3 else None
            words = sorted(groups) + [g for g in ('move', 'replace', 'correct', 'connect') if g in groups]
            i = rnd.choice(groups['buy' if not turn and 'buy' in groups and rnd.random() < .7 else rnd.choice(words)])
            if back: i = next((i for i, (l, _) in enumerate(T.steps(w, True, T.CONNS)) if l == back), i)
            if turn < len(START): i = next(i for i, (l, _) in enumerate(T.steps(w, True, T.CONNS)) if l == START[turn])
            label, f = next(itertools.islice(T.steps(w, True, T.CONNS), i, None))
            n = w.clone()
            frm = None
            if label.startswith('correct '): n.split(); frm = next(h[-1] for g, h in next(iter(n.eng.values())).hold.items() if g[1] == label.split()[1])
            n.log.append(label); f(n); w = n
            w.frm = frm if frm is not None else getattr(w, 'frm', None)
            yield w
def named(path):
    T.MAXP = 3; T.CONNS = 3; T.PENDING = T.BACK = T.CHANGE = T.ANEW = T.SIGN = 1
    for line in open(path):
        line = line.strip()
        if not line or line[0] == '#': continue
        line, _, h = line.partition(' => '); want = eval(h) if h else None
        first, *steps = line.split('; '); w = c.start(''.join(sorted(eval(first[len('connect 1 listing '):].split('}')[0] + '}')))); ok = True
        for lab in steps:
            if 'the other account' in lab: lab = lab.replace('the other account', 'Y' if w.names[lab.split()[1]][0] == 'X' else 'X')   # an older wording
            f = next((f for l, f in T.steps(w, True, 3) if l == lab), None)
            if f is None: SKIP.append((lab, line)); ok = False; break
            w = w.clone()
            if lab.startswith('correct'): w.split()
            w.log.append(lab); f(w); yield w
        if ok and want is not None:
            got = {a: v for a, v in w.eng['closed' if 'closed' in w.eng else 'base'].totals().items() if v}; HAND[fits(got, want)] += 1
            if not fits(got, want): WRONG.append((want, got, line))
DUMP = os.environ.get('DUMP')      # prints every history in which this piece acts
ACT = Counter()      # distinct histories in which a piece of the rule changed a decision
SKIP, WRONG, HAND = [], [], Counter()
def main():
    mode, args = sys.argv[1], sys.argv[2:]; t0 = time.time()
    it = walks(int(args[0]), int(args[1]), int(args[2])) if mode == 'rnd' else c.walks(int(args[0]), int(args[1]), int(args[2])) if mode == 'old' else named(args[0]) if mode == 'set' else c.states(c.start(args[1]), True, int(args[0]), int(args[2]), int(args[3]))
    n, held, bad, short, ids = 0, Counter(), Counter(), {}, set()
    low, seen = set(), set()
    pins = {}      # the rows known before the run: rule, kind of row and history, with every total
    if os.environ.get('PINS'):
        for line in open(os.environ['PINS']): x = json.loads(line); pins[(x['rule'], x['what'], '; '.join(x['log']))] = x['totals']
    met, new_rows, same = set(), [], Counter()
    rows, left_out = {'too low': set(), 'too high': set()}, Counter()      # the rules with a wrong total in this history, and how often only a rule without one piece has one
    def note(k, what, v, w):
        if 'BELOW' in what: rows['too low'].add(k)
        if what == 'account above the messages': rows['too high'].add(k)
        if pins and ('BELOW' in what or kind(w, k, what, v) == 'NOT EXPLAINED'):
            key = (k, what, '; '.join(w.log)); now = {r: {str(a): x for a, x in e.totals().items() if x} for r, e in w.eng.items()}
            if key in pins and all(now[r] == t for r, t in pins[key].items() if r in now): met.add(key); return
            if key not in new_rows: new_rows.append(key)
        if 'BELOW' in what:
            m, e = w.eng.get('main'), w.eng.get(k, next(iter(w.eng.values())))
            if k != 'main': same['main the same' if m and m.totals() == e.totals() else 'main not the same' if m else 'after a correction, no main'] += 1
        q = (k, what, kind(w, k, what, v) + (', NOT ABOVE THE REAL PURCHASES' if 'above' in what and isinstance(v, tuple) and v[1] <= bought(w, v[0]) else '')); bad[q] += 1
        if 'BELOW' in what: low.add('; '.join(w.log))
        if os.environ.get('FOUND') and ('BELOW' in what or q[2] == 'NOT EXPLAINED') and (k, what, '; '.join(w.log)) not in seen:
            seen.add((k, what, '; '.join(w.log)))
            print('FOUND', json.dumps({'rule': k, 'what': what, 'value': v, 'totals': {r: {a: x for a, x in e.totals().items() if x} for r, e in w.eng.items()}, 'log': w.log}), flush=True)
        if q not in short or len(short[q][1]) > len(w.log): short[q] = (v, w.log[:])
    for w in it:
        n += 1; ids.add(hash('; '.join(w.log)))
        held.update(x for x, y in kinds(w).items() if y)
        new = len(ids) > ACT['distinct']; ACT['distinct'] = len(ids)
        for r in rows.values(): r.clear()
        c.look(w, note)
        if new:
            for how, r in rows.items(): left_out.update((x, how) for x in r if x.startswith('x-') and 'closed' not in r)
        if new: ACT.update({x for e in w.eng.values() for x in e.acted})
        if new and DUMP and any(DUMP in e.acted for e in w.eng.values()): print('ACTS', '; '.join(w.log))
    print(json.dumps({'mode': sys.argv[1:], 'refuse': c.T.__dict__.get('REFUSE') or os.environ.get('REFUSE', '1'), 'histories': n, 'distinct': len(ids), 'sec': round(time.time() - t0)}))
    print('held', json.dumps(held)); print('checked', json.dumps(c.CHK))
    print('acted in', json.dumps(ACT))
    print('second checker', json.dumps(c.TWO))
    print('BELOW THE BANK', sum(v for q, v in bad.items() if 'BELOW' in q[1] and q[0] != 'main'), '| main', sum(v for q, v in bad.items() if 'BELOW' in q[1] and q[0] == 'main'), '| NOT EXPLAINED', sum(v for q, v in bad.items() if q[2] == 'NOT EXPLAINED'))
    print('HISTORIES BELOW', len(low), '| rows', dict(+same))
    for x in c.RULES:
        if x.startswith('x-'): print('LEFT OUT', x, '| too low only without it', left_out[x, 'too low'], '| too high only without it', left_out[x, 'too high'], '|')
    if pins:
        gone = sorted(set(pins) - met); print('PINNED', len(met), 'of', len(pins), '| NEW', len(new_rows), '| GONE', len(gone), '|')
        for word, rows in (('NEW', new_rows), ('GONE', gone)):
            for r in rows[:3]: print('  ', word, *r, sep=' | ')
    print('LOWER THAN THE REPLAY FROM THE START', sum(v for q, v in bad.items() if 'lower than' in q[1]))
    for q, v in sorted(bad.items()): print('  %-7s %-42s %-8d %s' % (q[0], q[1], v, q[2]))
    for q, (v, log) in sorted(short.items()): print('SHORTEST', q[0], '|', q[1], '|', q[2][:13], '|', v, '|', '; '.join(log))
    print('hand counts right', HAND[True], 'wrong', HAND[False], *WRONG[:5], sep='\n   ')
    print('HAND WRONG', HAND[False]); print('HISTORIES', 'ok' if n >= int(os.environ.get('LEAST') or 0) else 'TOO FEW')
    floor = int(os.environ.get('FLOOR') or 0)
    print('DISTINCT', len(ids), 'floor', floor, 'ok' if len(ids) >= floor else 'TOO FEW')
    print('not playable', len(SKIP), *('%s <- %s' % s for s in SKIP[:3]), sep='\n   ')
if __name__ == '__main__': main()
