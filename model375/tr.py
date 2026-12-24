"""Follows one history of w375 by its log text and prints what the engine holds after every step."""
import sys, w375
from w375 import *
def follow(log, conns=2, maxp=3, rule='cand', out=print):
    want = log.split('; ')
    w = W({rule: R[rule]}); w.cut = {}
    w.connect('1', {'X': 'PX1'}, {'PX1': None}); w.dig = {('1', 'PX1'): 'nX'}; w.accd = ['nX']
    def go(w, i):
        if i == len(want): return w
        for f in steps(w, conns, maxp):
            n = w.clone(); n.wrong = w.wrong
            for z in f(n):
                k = len(z.log)
                if z.log == want[:k] and k > i:
                    r = go(z, k)
                    if r:
                        chain.append(z); return r
    chain = []
    z = go(w, 0)
    if not z: out('NOT FOUND'); return
    for z in reversed(chain):
        e = z.first(); hold = {f: h[-1] for f, h in e.hold.items()}
        out(z.log[-1], '| totals', e.totals(), '| told', z.told(hold), '| hold', {f[1]: a for f, a in hold.items()})
        for i, l in enumerate(e.links): out('    link', i, l, 'tx', e.tx[l[0]])
    return z
if __name__ == '__main__':
    z = follow(sys.argv[1])
    if z:
        h = z.first().history(); print({k: v for k, v in h.items() if k == 'stm'}); print('msgs', z.msgs)
