from world import World
U = ('passes', 'along', 'entry')
SI = U + ('narrow_own', 'chunk', 'silent')
O = {'simple': SI + ('moved',), 'no moved': SI, 'hop': SI + ('moved', 'hop'), 'closed': SI + ('moved', 'closed'), 'ref': SI + ('moved', 'ref'), 'fixed': SI + ('moved', 'endall'), 'strict': U + ('strict', 'then', 'chunk'), 'main': (), 'wide old order': U + ('wide',), 'wide': U + ('wide', 'then', 'chunk'), 'narrow': U + ('narrow', 'then', 'chunk'), 'narrow_own': U + ('narrow_own', 'then', 'chunk'), 'narrow batch': U + ('narrow', 'then', 'batch'), 'narrow_own batch': U + ('narrow_own', 'then', 'batch'), 'wide batch': U + ('wide', 'then', 'batch'), 'pushed': (), 'now': U, 'before': U + ('before',), 'batch': U + ('batch',), 'overlap': U + ('overlap',),
     'batch+overlap': U + ('batch', 'overlap'), 'batch+before': U + ('batch', 'before'), 'pushed+before': ('before',),
     'never': U + ('never',)}   # deliberately broken: another feed's report never follows
def tot(w): return {k: sum(e.totals().values()) for k, e in w.eng.items()}
def show(w, name, feed, to, back):
    a = tot(w)
    for e in w.eng.values(): e.correct(feed, to)
    b = tot(w); exp = w.told({f: h[-1] for f, h in e.hold.items()})
    for e in w.eng.values(): e.correct(feed, back)
    c = tot(w)
    print(name, 'expected after the correction', exp)
    for k in a: print('   %-14s %d / %d / %d' % (k, a[k], b[k], c[k]))
def A(new):
    w = World(O); w.connect('1', {'X': 'P1', 'Y': 'P2'}, {'P1': None, 'P2': None})
    w.names['p'] = ('X', 100); w.sync('1'); w.names['q'] = ('Y', 100); w.sync('1'); w.names['q'] = ('Y', new); w.sync('1')
    w.remove('1'); show(w, 'A, p2 to %s:' % new, ('1', 'P2'), 0, 1)
def B2(new):
    w = World(O); w.connect('1', {'X': 'P1'}, {'P1': None}); w.names['p'] = ('X', 100); w.sync('1')
    w.connect('2', {'Y': 'Q'}, {'Q': None}); w.names['q'] = ('Y', 100); w.sync('2'); w.names['q'] = ('Y', new); w.sync('2')
    w.remove('1'); show(w, 'B2, q to %s:' % new, ('1', 'P1'), 1, 0)
def B():
    w = World(O); w.connect('1', {'X': 'P1'}, {'P1': None})
    w.names['p'] = ('X', 100); w.sync('1'); w.names['p'] = ('X', None); w.sync('1')
    w.connect('2', {'X': 'Q'}, {'Q': None}); w.names['q'] = ('X', 100); w.sync('2')
    w.remove('2'); w.remove('1'); show(w, 'B, not reachable:', ('2', 'Q'), 0, 1)
if __name__ == '__main__':
    A(None); A(9); B2(None); B2(9); B()

import os
if os.environ.get('FOLLOW'):
    O = {k: v + ('follow',) if k in ('closed', 'ref') else v for k, v in O.items()}

if int(os.environ.get('AGE', 0)): O = {k: v + ('age2',) if k in ('closed', 'ref', 'base') else v for k, v in O.items()}   # the age of a feed as #375 needs it, for identifiers that come back
O['skip'] = O['closed'] + ('nopend',)

O['slim'] = O['closed'] + ('without',)      # the three sentences of #375 left out
O['short'] = tuple(x for x in O['closed'] if x not in ('passes', 'along', 'narrow_own')) + ('without', 'short')      # 329's short form of #412: main's sync, and a reader with one sentence
for x in ('x-moment', 'x-tie', 'x-along', 'x-dumb', 'x-word', 'x-once', 'x-ownend', 'f-silent', 'f-less'): O[x] = O['closed'] + (x,)      # one piece of the rule left out, or a deliberate fault
if os.environ.get('JOIN'): O = {k: v + ('join' + os.environ['JOIN'],) if k != 'main' else v for k, v in O.items()}      # a trial rule for #432
if os.environ.get('PLANT'): O = {k: v + (os.environ['PLANT'],) if k in ('base', 'closed', 'slim') else v for k, v in O.items()}      # a deliberate fault in the rule itself, to see the checkers go red
