"""The bank's side: real accounts X, Y, real purchases, connections with identifiers; and the oracle.
The oracle never looks at the rule. It keeps the last word each feed got about each real purchase."""
from collections import Counter
import itertools
from engine import posted
from engine import E

import os
class World:
    def __init__(self, optsets):
        self.eng = {k: E(o) for k, o in optsets.items()}
        self.names = {}            # purchase -> [real, amount or None]
        self.lists = {}            # conn -> {real: feed}
        self.sent = {}             # ident -> amount or None last sent by the bank
        self.word = {}             # (feed, purchase) -> (time, amount or None)
        self.real = {}             # feed -> real account
        self.t = 0
        self.events = []           # (time, feed, purchase, amount or None), every word of the bank
        self.msgs = []             # (time, feed, identifier, amount or None): exactly what the bank sent
        self.active = {}           # time -> the feeds that live connections listed then
        self.beside = frozenset()  # pairs of feeds listed at the same time
        self.odd = frozenset()     # purchases whose withdrawal comes with a new copy of the same identifier in one update
        self.ver = {}              # purchase -> how often the bank gave it a new identifier
        self.log = []
        self.idn, self.owner, self.order, self.stale = {}, {}, (), ()

    def clone(self):
        n = World.__new__(World)
        n.eng = {k: e.clone() for k, e in self.eng.items()}
        n.names = dict(self.names)
        n.lists = {c: dict(l) for c, l in self.lists.items()}
        n.sent = dict(self.sent)
        n.word = dict(self.word)
        n.real = dict(self.real)
        n.t = self.t
        n.events = self.events[:]
        n.msgs = self.msgs[:]
        n.active = dict(self.active)
        n.beside = self.beside
        n.ver = dict(self.ver); n.odd = self.odd
        n.log = self.log[:]
        n.idn, n.owner, n.order, n.stale = dict(self.idn), dict(self.owner), self.order, self.stale
        return n

    def live_conns(self):
        e = next(iter(self.eng.values()))
        return [c for c, r in e.conn.items() if r is None]

    def listed_now(self):
        return frozenset(f for c in self.live_conns() for f in self.lists[c].values())

    def note_beside(self):
        fs = self.listed_now()
        self.beside |= {(f, g) for f in fs for g in fs if f != g}

    # ---- owner steps
    def connect(self, conn, listed, mapping):
        """listed: {real: feed name}; mapping: {feed name: account index or None (new)}"""
        self.lists[conn] = {}
        for r, f in listed.items():
            self.lists[conn][r] = (conn, f)
            self.real[(conn, f)] = r
        for e in self.eng.values():
            e.begin('connect')
            e.conn[conn] = None
            for r, f in listed.items():
                a = mapping[f]
                if a is None:
                    e.new_account((conn, f))
                else:
                    e.set_feed(a, (conn, f), False)
            e.finish()
        self.note_beside()

    def replace(self, conn, real, name):
        """A repair: the connection stays, the bank names the account `name` from now on; nothing is said under the old identifier."""
        old = self.lists[conn][real]
        self.lists[conn][real] = (conn, name)
        self.real[(conn, name)] = real
        for e in self.eng.values():
            e.replace(old, (conn, name))
        self.note_beside()

    def remove(self, conn):
        for e in self.eng.values():
            e.remove(conn)

    # ---- bank steps
    def pending(self, conn):
        """What the bank sends at the next sync: every difference between its truth and what it sent."""
        rem, snt = [], []
        for f, d in self.stale:
            if f[0] == conn and f not in self.lists[conn].values() and self.sent.get(d) is not None and self.owner.get(d) == f:
                rem.append((f, d, None))
        for r, f in sorted(self.lists[conn].items()):
            for x, (real, amt) in self.names.items():
                if real != r:
                    o = self.idn.get((f, x), f[1] + '.' + x)
                    if self.sent.get(o) is not None and self.owner.get(o) == f and real not in self.lists[conn]:
                        rem.append((f, o, None))      # moved to an account this connection does not list
                    continue
                k = self.ver.get(x, 0)
                for old in range(k):      # a new identifier is no word about the purchase
                    o = f[1] + '.' + x + "'" * old
                    if self.sent.get(o) is not None:
                        rem.append((self.owner.get(o, f), o, None if amt is not None else x))
                d = self.idn.get((f, x), f[1] + '.' + x) + "'" * k
                was = self.sent.get(d)
                if amt is None:
                    if was is not None:
                        rem.append((self.owner.get(d, f), d, x))
                elif was != amt or self.owner.get(d, f) != f:
                    snt.append((f, d, x, amt))
        rem = [m for m in rem if m[1] not in {d for _, d, _, _ in snt}]
        rem.sort(key=lambda m: self.order.index(m[2]) if m[2] in self.order else -1 if m[2] is None else 9)
        return rem, snt + [(f, d, x, self.sent[d]) for f, d, x in rem if x in self.odd]

    def sync(self, conn, rem=None, snt=None, words=True):
        if rem is None:
            rem, snt = self.pending(conn)
        if not rem and not snt:
            return
        self.t += 1
        self.active[self.t] = self.listed_now()
        for f, d, x in rem:
            self.sent[d] = None
            self.msgs.append((self.t, f, d, None))
            if words and x:
                self.word[(f, x)] = (self.t, None)
                self.events.append((self.t, f, x, None))
        for f, d, x, amt in snt:
            if d in {d for _, d, _ in rem}: continue      # the removal wins (ADR-0006 decision 6)
            g = self.owner.get(d, f)
            if g != f and self.sent.get(d) is not None:       # the bank now says this purchase of `f`, no longer of `g`
                self.msgs.append((self.t, g, d, None))
            self.owner[d] = f
            self.sent[d] = amt
            self.msgs.append((self.t, f, d, amt))
            self.word[(f, x)] = (self.t, amt)
            self.events.append((self.t, f, x, amt))
        for e in self.eng.values():
            e.sync(conn, [d for _, d, _ in rem], [(f, d, a) for f, d, _, a in snt])

    def move(self, x, to=None):
        """The bank books `x` in the other real account; it keeps its identifier on every connection that lists both."""
        r, amt = self.names[x]; to = to or ('Y' if r == 'X' else 'X')
        for c in self.live_conns():
            g, h = self.lists[c].get(r), self.lists[c].get(to)
            if g and h:
                self.idn[(h, x)] = self.idn.get((g, x), g[1] + '.' + x)
        self.names[x] = (to, amt)

    # ---- oracle
    def expected(self, hold):
        """hold: feed -> account. Returns account -> (lower, upper), or None where the messages do not decide.
        A report stands until its own feed, or a feed that spoke of the same purchase after it had ended, says otherwise."""
        by = {}
        for f, a in hold.items():
            by.setdefault(a, {}).setdefault(self.real[f], []).append(f)
        out, self.joined = {}, {}
        for a, reals in by.items():
            if len(reals) > 1 and not all((f, g) in self.beside for r, fs in reals.items() for f in fs
                                          for q, gs in reals.items() if q != r for g in gs):
                out[a] = None      # a wrong answer nobody corrected: the messages fit one real account too
                self.joined[a] = self.bounds([f for f, h in hold.items() if h == a])
                continue
            lo, up = Counter(), 0
            for r, feeds in reals.items():
                stand, maybe = {}, []
                for (f, x), (t, amt) in self.word.items():
                    if f not in feeds or amt is None:
                        continue
                    end = max(u for u, fs in self.active.items() if f in fs)
                    over, known, maybe_same = False, False, False
                    inforce = {}                # what another feed said last while f could still answer
                    for u, g, y, v in self.events:
                        if g == f or hold.get(g) != a:
                            continue
                        if self.real[g] != r and (g[0] == f[0] or (f, g) not in self.beside):
                            continue            # accounts one connection lists together are two accounts
                        if self.real[g] == r and y == x:
                            if u <= end:
                                inforce[g, y] = v
                            else:
                                over = True
                                known |= v == amt
                        elif self.real[g] != r:
                            if u <= end:
                                inforce[g, y] = v
                            elif inforce.get((g, y)) == amt:
                                maybe_same = True   # one purchase of one account would send the same messages
                    known |= any(v == amt for (g, y), v in inforce.items() if y == x and self.real[g] == r)
                    if maybe_same and not over:
                        maybe.append(amt)
                    elif not over:
                        stand.setdefault(f, []).append((amt, x))
                    elif not known:
                        maybe.append(amt)       # no message links it to the later feed's report
                one = Counter()
                for l in stand.values():        # equal purchases count as often as the feed that reports the most
                    one |= Counter(m for m, _ in l)
                lo |= one
                up += sum(m for m, _ in {y for l in stand.values() for y in l}) + sum(maybe)
            out[a] = (sum(m * n for m, n in lo.items()), up)
        return out

    def bounds(self, feeds):
        """Of an account that a wrong answer joined: at least what each live feed reports, at most what all feeds last reported."""
        said = {f: sum(m for (g, _), (_, m) in self.word.items() if g == f and m is not None) for f in feeds}
        now = self.listed_now()
        return max([v for f, v in said.items() if f in now] or [0]), sum(said.values())

    def before_return(self, f, now):
        """The standing amounts of `f` that it last said before another feed of its connection took its place, when `f` came back since,
        also when its connection was removed after that.
        The feed between may have spoken of the same purchases: the messages allow both, so the lower limit leaves them out."""
        steps = sorted(u for u, fs in self.active.items() if any(g[0] == f[0] for g in fs))
        named = [u for u in steps if f in self.active[u]]
        gap = [u for u in steps if named and named[0] < u and (u < named[-1] or f in self.listed_now()) and f not in self.active[u]]      # a removal says nothing new
        if not gap: return Counter()
        last = {d: t for t, h, d, _ in self.msgs if h == f}
        return Counter(v for d, v in now.items() if v is not None and last[d] < gap[-1])
    def mixed_up(self, hold, a, over):
        """From the messages only: whether `over`, what account `a` counts above them, can be left over from purchases that look equal.
        A removed connection can report one of two purchases that another connection reports with the same amount. No message says
        which one, so its report may follow the wrong one, and nobody can end it any more. So `over` is explained only when it is made up of
        amounts that identifiers joined by equal amounts were reported with: at most one for each report of the removed connection
        that still stood at its end and for each time one of these identifiers was changed or withdrawn, and only when one
        of the connections reported two of them side by side."""
        live, said, now, feeds, side, turns = self.live_conns(), {}, {}, {}, set(), Counter()
        for t, f, d, v in self.msgs:
            k = (f[0], d); v = v if posted(v) else None
            if now.get((f, d)) not in (None, v): turns[k] += 1
            now[f, d] = v
            if v is None: continue
            said.setdefault(k, set()).add(v); feeds.setdefault(k, set()).add(f)
            side |= {frozenset((k, (g[0], e))) for (g, e), m in now.items() if m is not None and g[0] == f[0] and e != d}
        near = {k: {o for o in said if o[0] != k[0] and said[o] & said[k]} for k in said}
        done, sums = set(), {0}
        for k in sorted(said):
            if k in done: continue
            group, todo = {k}, [k]
            while todo:
                for o in near[todo.pop()] - group: group.add(o); todo.append(o)
            done |= group
            if not any(frozenset((x, y)) in side for x in group for y in group if x[0] == y[0] and x != y): continue
            if not any(hold.get(f) == a for x in group for f in feeds[x]): continue
            amounts = set().union(*(said[x] for x in group))
            left = {0: 0}
            for x in sorted(group):
                if x[0] not in live and any(now[f, x[1]] is not None for f in feeds[x]):
                    for u, n in list(left.items()):
                        for m in amounts: left[u + m] = min(n + 1, left.get(u + m, 99))
            most = sum(turns[x] for x in group)
            left = {u for u, n in left.items() if n <= most}
            sums = {u + m for u in sums for m in left}
        return over in sums

    def two_names(self, hold, a, over):
        """From the messages only: whether `over`, what account `a` counts above them, comes from this: one feed once reported several identifiers side by side, which
        are different purchases, and the connection never withdrew an old one, although it says fewer now under the identifiers of a younger feed."""
        now, side = {}, Counter()
        for t, f, d, v in self.msgs:
            if v is None or not posted(v): now.pop((f, d), None)
            else: now[f, d] = v
            for g, n in Counter(g for g, _ in now).items(): side[g[0]] = max(side[g[0]], n)
        first, end = {}, {}
        for u in sorted(self.active):
            for f in self.active[u]: first.setdefault(f, u); end[f] = u
        # replaced: the bank went on listing accounts on this connection, and this identifier no more
        replaced = {f for f in end if any(g[0] == f[0] and end[g] > end[f] for g in end)}
        last = {(f, d): v for _, f, d, v in self.msgs}; sums = {0}
        for m in {v for v in last.values() if v is not None and posted(v)}:
            n = 0
            for c in side:
                said = {(f, d) for (f, d), v in last.items() if v == m and f[0] == c and hold.get(f) == a}
                old = {d for f, d in said if f in replaced}; young = {d for f, d in said if any(g in replaced and hold.get(g) == a and first[g] < first[f] for g in first if g[0] == c)}
                if old and young: n = max(n, min(side[c], len(old | young)) - 1)
            sums |= {u + m * i for u in sums for i in range(n + 1)}
        return over in sums - {0}

    def brought_back(self, hold, a, over):
        """From the messages only: whether `over`, what account `a` counts above them, can be old reports that a purchase brought back with it.
        The connection withdrew a purchase under several identifiers and then sent it again under one of them, so the reports that
        ended with it came back. Later it withdrew that identifier in an update that no longer listed its feed, or moved it to
        another feed, which ends only this one report. So one other report whose own last word is a withdrawal may still be counted,
        at the amount it had then or at one the connection said later, in the account of a feed that reported either identifier."""
        words = {}
        for t, f, d, v in self.msgs: words.setdefault((f, d), []).append((t, v if posted(v) else None))
        free = {}
        for (f, d), ws in words.items():
            for (t0, v0), (t1, v1), (t2, v2) in zip(ws, ws[1:], ws[2:]):
                if v0 is not None or v1 is None or v2 is not None: continue
                if f in self.active.get(t2, ()) and not any(h != f and h[0] == f[0] and e == d and (t2, v1) in us for (h, e), us in words.items()): continue
                later = {v for (h, _), us in words.items() if h[0] == f[0] for t, v in us if t > t2 and v is not None}
                for (g, e), us in words.items():
                    if (g, e) != (f, d) and g[0] == f[0] and us[-1][1] is None and us[-1][0] <= t2 and any(v == v1 for _, v in us) \
                            and a in {hold.get(h) for h, x in words if x in (d, e)}: free.setdefault((g, e), set()).update({v1} | later)
        sums = {0}
        for ms in free.values(): sums |= {u + m for u in sums for m in ms}
        return over in sums

    def told(self, hold):
        """The oracle: only the bank's messages and the owner's answers (hold: feed -> account), never which purchase is which.
        1. What a feed last said stands, and equal purchases of an account count as often as the feed that reports the most of them.
        2. What an ended feed said falls only when another feed of the account, one its connection did not list beside it, reported as
           many equal purchases when it ended or later and reports fewer now; several such feeds, or a purchase withdrawn while
           an equal one came under a new identifier, give a range. For the upper limit, what an identifier withdraws in an update that
           no longer lists it is a word about its own report only, and a purchase the ended feed withdrew itself after it had ended
           may be the one the other feed lost.
        3. A bank lists each of its accounts once per connection, so feeds one connection listed side by side are different real accounts
           whose purchases are different purchases: in one account they add up. Feeds of different connections, or of one connection
           one after the other, may speak of the same purchases: there the largest number counts."""
        out, groups, self.bag = {}, {}, {}
        for f, a in hold.items():
            groups.setdefault(a, []).append(f)
        listed = self.listed_now()
        for a, feeds in groups.items():
            now = {f: {} for f in feeds}
            for t, f, d, v in self.msgs:
                if f in now:
                    now[f][d] = v if posted(v) else None      # pending counts nowhere: sent as pending, a posted purchase is posted no more
            count = {f: Counter(v for v in ds.values() if v is not None) for f, ds in now.items()}
            lo, up, lows, highs = Counter(), Counter(), {}, {}
            for f in feeds:
                low, high = Counter(count[f]) - self.before_return(f, now[f]), Counter(count[f])
                if f not in listed and count[f]:
                    end = max([u for u, fs in self.active.items() if f in fs] or [0])
                    losses = {m: [] for m in count[f]}
                    stood = {}
                    for t, h, d, v in self.msgs:
                        if h == f and t <= end:
                            stood[d] = v if posted(v) else None
                    own = Counter(v for d, v in stood.items() if v is not None and now[f][d] != v)
                    for g in feeds:
                        if g == f or g[0] == f[0] and (f, g) in self.beside:
                            continue
                        at, ever, most, word = {}, set(), Counter(), {}
                        times = sorted({t for t, h, _, _ in self.msgs if h == g})
                        for u in [None] + [u for u in times if u > end]:
                            for t, h, d, v in self.msgs:
                                if h == g and (t <= end if u is None else t == u):
                                    at[d] = v if posted(v) else None
                                    if g in self.active.get(t, ()):
                                        word[d] = at[d]
                            ever |= {(d, v) for d, v in at.items() if v is not None}
                            most |= Counter(m for d, m in ever if at[d] is not None)
                        each, last = Counter(m for _, m in ever), Counter(v for v in word.values() if v is not None)
                        for m, n in count[f].items():
                            left = min(n, count[g][m])
                            # an identifier withdrawn while an equal one came may be one purchase under a new name, or two
                            losses[m].append((max(0, min(n, most[m] - own[m]) - min(n, last[m])), min(n, each[m]) - left))
                    for m, l in losses.items():
                        low[m] = max(0, low[m] - sum(y for _, y in l))
                        high[m] -= max([x for x, _ in l] or [0])
                lows[f], highs[f] = low, high
            for some in range(1, len(feeds) + 1):
                for fs in itertools.combinations(feeds, some):
                    if all(f[0] == g[0] and (f, g) in self.beside for f, g in itertools.combinations(fs, 2)):
                        lo |= sum((lows[f] for f in fs), Counter())
                        up |= sum((highs[f] for f in fs), Counter())
            out[a] = (sum(m * n for m, n in lo.items()), sum(m * n for m, n in up.items())); self.bag[a] = lo
        return out
