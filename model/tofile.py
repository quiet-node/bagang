"""Writes histories in words, one per line, as files the player of the real engine reads. usage: tofile.py <histories> <out>
Every total is the model's after that step; the long and the short reader must agree on it, and it must lie inside what the bank's messages allow."""
import sys
src, dest = sys.argv[1:3]; sys.argv = ["gen11.py", "1", dest, '0', '0', '14']
exec(open('gen11.py').read().split('\nseen = set()')[0])
for k in ('PENDING', 'BACK', 'CHANGE'): setattr(enum8, k, 1)
enum8.CONNS, enum8.MAXP = 3, 3; tot = Counter(); files = []
for line in open(src):
    labs = line.strip().split('; ')
    if not labs[0]: continue
    lst = eval(labs[0].split('listing ')[1]); w = W({'closed': O['closed'], 'short': O['short']}); w.eng['closed'] = Rec(O['closed'])
    w.two, w.unnamed = 2, frozenset(); w.connect('1', lst, {f: None for f in lst.values()}); w.eng['closed'].say('name', '1'); fault = None
    for lab in labs[1:]:
        f = next((f for l, f in enum8.steps(w, True, 3) if l == lab), None)
        if f is None: fault = 'not playable: ' + lab.split()[0]; break
        n = w.clone(); r = n.eng['closed']; before = n.unnamed; n.log.append(lab); f(n)
        if not all([later(r, c) for c in sorted(n.unnamed - before)]): fault = 'the bank lost its name after a correction'; break
        for c in sorted((before - n.unnamed) | (set(n.lists) - set(w.lists) - n.unnamed)): r.say('name', c)
        w = n; t = r.totals(); told = w.told({g: h[-1] for g, h in r.hold.items()})
        if lab.startswith('correct'):      # the step of a correction ends with its totals
            if not r.ops[-1].startswith('= '): w.right()
        if Counter(t) != Counter(w.eng['short'].totals()): fault = 'the two readers differ'; break
        for a in range(len(r.acc)):
            lo, up = told.get(a, (0, 0)); tot['totals'] += 1; tot['exactly what the messages say' if lo == t[a] == up else 'inside a range' if lo <= t[a] <= up else 'ABOVE' if t[a] > up else 'BELOW'] += 1
    if not fault and not reach(w.eng['closed'].ops): fault = 'two live connections with the name of the bank'
    tot[fault or 'histories'] += 1
    if not fault: files.append('# ' + '; '.join(labs) + '\n' + '\n'.join(w.eng['closed'].ops) + '\n')
open(dest, 'w').write('\n'.join(files)); print(dict(tot))
