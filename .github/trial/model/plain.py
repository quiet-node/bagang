"""One history as plain events for the second checker: what the bank sent, what the owner decided, what is real. No total in it."""
def name(d): return d.split('.', 1)[1].rstrip("'")
def plain(w):
    e = next(iter(w.eng.values())); ev = []
    for o in w.ops:
        if o[0] == 'connect': ev.append(['connect', o[1], [[f, w.real[(o[1], f)]] for f in o[2]]])
        elif o[0] == 'replace': ev.append(['replace', o[1][0], o[1][1], o[2][1]])
        elif o[0] == 'remove': ev.append(['remove', o[1]])
        else: ev.append(['sync', o[1], [[d, name(d)] for d in o[2]], [[f[1], d, name(d), a] for f, d, a in o[3]]])
    return {'events': ev, 'answers': [[f[0], f[1], h[-1]] for f, h in sorted(e.hold.items())], 'real': {x: [r, m] for x, (r, m) in sorted(w.names.items())}, 'accounts': len(e.acc)}
