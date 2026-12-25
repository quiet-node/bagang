"""The sync and correction rules of Bagang, copied from the Rust code function by function.
Options (set of str):
  age2    : age of a feed also from being named again (v2), else its first link (main, #412)
  batch   : the correction replays syncs in order across feeds, else feed by feed (#412)
  passes  : withdrawals of not-live feeds first (uncommitted #412, v2)
  along   : a bank's own later withdrawal of a report that went along is journaled (uncommitted #412)
  entry   : an ended report follows a newer one only when that one ended first (uncommitted #412, v2)
  holder  : a feed no account names belongs to the account the journal says (v2)
  overlap : two feeds of one connection that accounts named at the same time are never names of one purchase (candidate)
  before  : another feed's report follows a statement only when that feed had ended before it, at that time (candidate of 329)
"""
from collections import Counter
import os
PEND = 10**6      # an amount from here on is pending: the bank's report of a purchase it has not posted (or posts no more)
ONCE = int(os.environ.get('ONCE', 2))
COUNT = int(os.environ.get('COUNT', 0))      # with ONCE=0: only counts the histories that have the shape
STRICT = int(os.environ.get('STRICT', 1))
ENDED = int(os.environ.get('ENDED', 1))      # 1: a report that ended is judged by who left before it, also when it was not the word
SINGLE = int(os.environ.get('SINGLE', 0))      # 1: a single report is its own word although its account does not hold the transaction
def posted(amt): return amt is not None and amt < PEND
REFUND, DAY = 40000, 10000      # an amount is a code: only equality counts for a match. 40100 = a refund of 100, 10100 = 100 a day later
def cents(amt): return (amt % DAY) * (-1 if amt >= REFUND else 1)
def show(amt):
    p = amt >= PEND; amt -= PEND * p
    return '%d%s%s' % (cents(amt), '?' * p, '@1' if amt // DAY % 4 else '')
REFUSE = int(os.environ.get('REFUSE', '1'))
DUMB = int(os.environ.get('DUMB', '0'))
MOMENT = int(os.environ.get('MOMENT', '0'))
JOIN_ON = frozenset(('join1', 'join2', 'join3'))
ALONG = int(os.environ.get('ALONG', '1'))
WORD1 = int(os.environ.get('WORD1', '1'))   # a withdrawal is a live feed's word only when that feed's account holds the transaction
RENEW = int(os.environ.get('RENEW', '0'))   # an identifier said again under a feed that came back is written down as a new report, for #375
OWNEND = int(os.environ.get('OWNEND', '1'))   # a replay writes down, like a sync, that the bank itself withdrew a report that had gone along before
TIE = int(os.environ.get('TIE', '1'))

LIVE = None

W412 = {'strict', 'wide', 'narrow', 'narrow_own'}   # what `ended` means for a report that goes along, judged at the statement:
#   wide       : its connection was removed, or no account names the feed any more
#   narrow     : its connection was removed; a feed of the speaking connection goes along as on main (any earlier name)
#   narrow_own : its connection was removed, or, for a feed of the speaking connection, no account names it any more

class Refused(Exception):
    pass

class E:
    def __init__(self, opts=()):
        self.o = frozenset(opts)
        self.links = []   # (tx, conn, feed, ident, removed_at); id = index + 1
        self.tx = []      # (acct, amt)
        self.acc = []     # (feed or None, closed)
        self.conn = {}    # conn -> removed batch or None
        self.ev = []      # journal
        self.merged = frozenset(); self.now = 0; self.linked = {}; self.ended = {}; self.byold = set()
        self.hold = {}    # feed -> accounts ever, last is now
        self.since = {}   # feed -> (link, entry)
        self.replaying = None
        self.side = frozenset()   # #432: the same pairs, kept only for the trial rule
        self.over = frozenset()   # pairs of feeds of one connection that accounts named at the same time

    def clone(self):
        n = E.__new__(E)
        n.o = self.o
        n.links = self.links[:]
        n.tx = self.tx[:]
        n.acc = self.acc[:]
        n.conn = dict(self.conn)
        n.swapped = self.swapped; n.side = self.side; n.line = self.line; n.acted = self.acted
        n.ev = self.ev[:]
        n.merged = self.merged; n.now = self.now; n.linked = dict(self.linked); n.ended = dict(self.ended); n.byold = set(self.byold)
        n.hold = dict(self.hold)
        n.since = dict(self.since)
        n.over = self.over; n.side = self.side
        n.replaying = None
        return n

    # ---- journal and basics
    def begin(self, op):
        self.now += 1
        self.ev.append(('B', op, self.now))
        self.linked[self.now] = len(self.links)
        self._named_before = {a[0] for a in self.acc if a[0]}

    def finish(self):
        now = [a[0] for a in self.acc if a[0] and self.conn.get(a[0][0]) is None]
        self.side |= {frozenset((f, g)) for f in now for g in now if f != g and f[0] == g[0]}
        """After a batch: a feed that an account names again is the newest from here on."""
        for a in self.acc:
            f = a[0]
            if f and f not in self._named_before:
                if f in self.since:
                    self.since[f] = (len(self.links) + 1 if self.op_links is None else self.op_links + 1, len(self.ev))
                    self.ev.append(('S', f, self.since[f]))
                else:
                    self.since[f] = (0, 0)
        self.op_links = None
        self.note()

    def note(self):
        if os.environ.get('JOIN'):
            fs = [a[0] for a in self.acc if a[0]]
            self.side |= {frozenset((f, g)) for f in fs for g in fs if f != g and f[0] == g[0]}
        if 'overlap' in self.o:
            fs = [a[0] for a in self.acc if a[0]]
            self.over |= {frozenset((f, g)) for f in fs for g in fs if f != g and f[0] == g[0]}

    op_links = None

    def give(self, feed, a):
        h = self.hold.get(feed, ())
        if not h or h[-1] != a:
            self.hold[feed] = h + (a,)
            self.ev.append(('H', feed, a))

    def set_feed(self, a, feed, closed):
        self.acc[a] = (feed, closed)
        self.ev.append(('N', a, feed))
        if feed:
            self.give(feed, a)

    def new_account(self, feed, closed=False):
        self.acc.append((None, closed))
        self.set_feed(len(self.acc) - 1, feed, closed)
        return len(self.acc) - 1

    def named(self, feed):
        for a in self.acc:
            if a[0] == feed:
                return True
        return False

    def account_of(self, feed):
        for i, a in enumerate(self.acc):
            if a[0] == feed:
                return i
        if 'holder' in self.o and feed in self.hold:
            return self.hold[feed][-1]
        return None

    def reported(self, a):
        f = self.acc[a][0]
        return f is not None and self.conn[f[0]] is None

    def end(self, i, again=False):
        t, c, f, d, _ = self.links[i]
        self.links[i] = (t, c, f, d, self.now)
        self.ended[i] = len(self.ev)
        self.ev.append(('E', f, d, t))

    def link(self, feed, t, ident):
        self.links.append((t, feed[0], feed, ident, None))
        self.ev.append(('L', feed, ident, t))

    def counted(self, t):
        return any(l[0] == t and l[4] is None for l in self.links)

    # ---- age
    def age(self, feed, first):
        if 'age2' in self.o:
            s = self.since.get(feed, (0, 0))
            return (max(first, s[0]), s[1] if s[0] >= first else 0)
        return first

    def earlier_name(self, conn, name, ident):
        upto = self.linked.get(self.now) if MOMENT and 'x-moment' not in self.o and self.replaying is not None else None
        v = self.named_earlier(conn, name, ident, upto)
        if upto is not None and v != self.named_earlier(conn, name, ident, None): self.acted |= {'moment'}
        return v

    def named_earlier(self, conn, name, ident, upto):
        n, o = {}, {}
        for i, l in enumerate(self.links):
            if upto is not None and i >= upto:
                break
            if l[1] == conn:
                if l[3] == name:
                    n.setdefault(l[2], i + 1)
                if l[3] == ident:
                    o.setdefault(l[2], i + 1)
        for f in n:
            if f in o:
                return False
        if self.over and any(frozenset((f, g)) in self.over for f in n for g in o):
            return False
        if 'age2' in self.o:
            return all(self.age(f, a) < self.age(g, b) for f, a in n.items() for g, b in o.items())
        return all(a <= b for a in n.values() for b in o.values())

    # ---- reads
    def held(self, conn, feed, ident):
        best = None
        for i, l in enumerate(self.links):
            if l[1] == conn and l[3] == ident:
                live = l[4] is None
                k = (not live, live and l[2] != feed, live and not self.named(l[2]), -i)
                if best is None or k < best[0]:
                    best = (k, i)
        if best is None:
            return None
        i = best[1]
        l = self.links[i]
        return (i, l[2] == feed, l[0], l[4], self.tx[l[0]])   # link, own, tx, removed_at, facts

    def reports_of(self, conn, ident, decided):
        r = []
        for i, l in enumerate(self.links):
            if l[4] is not None:
                continue
            mine = l[1] == conn and l[3] == ident
            if mine:
                r.append((0, i))
            elif decided is not None and l[0] == decided:
                if l[1] == conn and not self.earlier_name(conn, l[3], ident):
                    continue
                if self.o & W412:
                    said, nobody = l[2], False
                    if 'follow' in self.o and l[1] == conn:      # one identifier has one word: the feed it was last said under
                        at = self.tx[l[0]][0]
                        same = [m[2] for m in self.links if m[0] == l[0] and m[4] is None and m[1] == conn and m[3] == l[3]]
                        held = [f for f in same if self.hold[f][-1] == at]
                        said = next((f for f in held if not self.gone(f, True)), held[0]) if TIE and 'x-tie' not in self.o and held else held[0] if held else said
                        if held and self.gone(said, True) != self.gone(held[0], True): self.acted |= {'tie'}
                        nobody = not held and (len(set(same)) > 1 or not SINGLE)
                    if not (STRICT and nobody) and not self.gone(said, l[1] == conn):
                        continue
                elif l[1] != conn and (self.conn[l[1]] is None or 'short' in self.o and self.conn[l[1]] >= self.now) or 'never' in self.o or 'before' in self.o and not self.ended_before(l[2]):
                    continue
                r.append((1, i))
        r.sort()
        return [i for _, i in r]

    def gone(self, feed, own):
        c = self.conn[feed[0]]
        if c is not None and c < self.now:
            return 'f-keep' not in self.o      # the deliberate fault: a removed connection's report outlives the purchase
        if 'wide' in self.o or own and 'narrow_own' in self.o:
            return self.ended_before(feed)
        return own and 'narrow' in self.o

    def ended_before(self, feed):
        """Whether `feed` had ended at the statement now applied: its connection removed, or no account naming it any more."""
        c = self.conn[feed[0]]
        if c is not None and c < self.now:
            return True
        if self.replaying is None:
            return not self.named(feed)
        return self.replaying['unnamed'](feed, self.now)

    def ended_with(self, feed, ident, t, ended):
        c = []
        began = min((self.ended[i] for i, l in enumerate(self.links) if l[0] == t and l[4] == ended and l[1] == feed[0] and l[3] == ident), default=0)
        for i, l in enumerate(self.links):
            if l[0] == t and l[4] == ended and l[2] != feed:
                if ALONG and 'x-along' not in self.o and l[3] != ident and self.ended[i] < began:
                    self.acted |= {'along'}
                    continue      # it ended before the withdrawal of `ident` began: the bank withdrew it itself
                if any(m[2] == l[2] and m[3] == l[3] for m in self.links[i + 1:]):
                    continue
                c.append((l[3] != ident, -i))
        c.sort()
        out, feeds = [], set()
        for _, i in c:
            l = self.links[-i]
            if l[1] != feed[0] or l[3] == ident or self.earlier_name(feed[0], l[3], ident):
                if l[2] not in feeds:
                    feeds.add(l[2])
                    out.append(-i)
        return out

    def has_live(self, feed, t):
        return any(l[0] == t and l[4] is None and l[2] == feed for l in self.links)

    def linked_otherwise(self, conn, ident, t):
        for l in self.links:
            if l[0] == t and (l[1] != conn or (l[4] is None and l[3] != ident)):
                return True
            if l[1] == conn and l[3] == ident and l[4] is None and l[0] != t:
                return True
        return False

    def copies(self, p):
        c = {i: [] for i, t in enumerate(self.tx) if t == p}
        for i, l in enumerate(self.links):
            if l[4] is None and l[0] in c:
                c[l[0]].append(i)
        return c

    def matching(self, feed, older, facts):
        if not posted(facts[1]): return None      # a pending purchase matches nothing
        feeds = {feed} | {self.links[i][2] for i in older}
        conns = {f[0] for f in feeds}
        best = None
        for t, ls in self.copies(facts).items():
            fs = {self.links[i][2] for i in ls}
            if fs & feeds:
                continue
            if JOIN_ON & self.o and self.two_purchases(older, ls):
                self.acted |= {'join'}
                continue
            k = (not ls, any(f[0] in conns for f in fs), -len(ls), t)
            if best is None or k < best[0]:
                best = (k, t)
        return best[1] if best else None

    def names_apart(self, c, d, e):
        """#432: whether two identifiers of one removed connection are two purchases."""
        if d == e: return False
        fs, gs = [{l[2] for l in self.links if l[1] == c and l[3] == x} for x in (d, e)]
        if 'join3' in self.o:      # one purchase only when the stored links say so: one transaction had a link of each
            return not {l[0] for l in self.links if l[1] == c and l[3] == d} & {l[0] for l in self.links if l[1] == c and l[3] == e}
        if any(frozenset((f, g)) in self.side for f in fs for g in gs): return True
        return not ('join2' in self.o and (self.named_earlier(c, d, e, None) or self.named_earlier(c, e, d, None)))

    def two_purchases(self, some, others):
        for i in some:
            c, d = self.links[i][1], self.links[i][3]
            if self.conn[c] is not None and any(self.links[j][1] == c and self.names_apart(c, d, self.links[j][3]) for j in others):
                return True
        return False

    def purchases_of(self, c, conn):
        """How many of the copies `c` a removed connection reports as purchases of their own."""
        groups = []
        for ls in c.values():
            ids = {self.links[i][3] for i in ls if self.links[i][1] == conn}
            if not ids: continue
            same = [g for g in groups if any(not self.names_apart(conn, a, b) for a in g for b in ids)]
            groups = [g for g in groups if g not in same] + [set().union(ids, *same)]
        return len(groups)

    # ---- writes
    def update(self, h, facts):
        if self.tx[h[2]] != facts:
            self.tx[h[2]] = facts
            self.ev.append(('T', h[2], facts))
        if h[3] is not None:
            t, c, f, d, _ = self.links[h[0]]
            self.links[h[0]] = (t, c, f, d, None)
            self.ev.append(('L', f, d, t))

    def take(self, feed, ident, h, facts):
        if RENEW and h[1] and h[3] is None and any(l[4] is None and l[0] == h[2] and l[1] == feed[0] and l[3] == ident and l[2] != feed for l in self.links[h[0] + 1:]):
            self.end(h[0]); h = (h[0], False, h[2], self.now) + tuple(h[4:])
        if h[1]:
            self.update(h, facts)
        else:
            self.link(feed, h[2], ident)
            self.update((h[0], h[1], h[2], None, h[4]), facts)

    def link_again(self, older, t):
        for i in older:
            l = self.links[i]
            self.link(l[2], t, l[3])

    def put(self, feed, ident, older, facts):
        t = self.matching(feed, older, facts)
        if t is None:
            self.tx.append(facts)
            t = len(self.tx) - 1
            self.ev.append(('T', t, facts))
        self.link(feed, t, ident)
        self.link_again(older, t)
        return t

    def report(self, feed, ident, h, facts):
        left = h[2]
        same = h[4] == facts
        alone = not self.linked_otherwise(feed[0], ident, left)
        if h[3] is not None:
            older = self.ended_with(feed, ident, left, h[3])
            taken = self.has_live(feed, left) or any(self.has_live(self.links[i][2], left) for i in older)
            m = self.matching(feed, older, facts)
            elsewhere = m is not None and m != left and self.counted(m)
            stays = not elsewhere and (alone or (same and not taken))
        else:
            older = self.reports_of(feed[0], ident, left)
            free = h[1] or not self.has_live(feed, left)
            stays = free if same else alone
        if stays:
            self.take(feed, ident, h, facts)
            if h[3] is not None:
                self.link_again(older, left)
            return left
        if h[3] is None:
            for i in older:
                self.end(i)
            older = [i for i in older if self.links[i][2] != feed]
        return self.put(feed, ident, older, facts)

    def place(self, feed, ident, h, facts, changed):
        changed.add(facts)
        if h is None:
            return self.put(feed, ident, [], facts)
        changed.add(h[4])
        return self.report(feed, ident, h, facts)

    def settle(self, p):
        if not posted(p[1]): return
        while True:
            c = {t: ls for t, ls in self.copies(p).items() if ls}
            if not c:
                return
            n = Counter()
            for ls in c.values():
                for f in {self.links[i][2] for i in ls}:
                    n[f] += 1
            join = bool(JOIN_ON & self.o)
            most = max(n.values())
            if join:
                more = max([self.purchases_of(c, k) for k in {self.links[i][1] for ls in c.values() for i in ls} if self.conn[k] is not None], default=0)
                if len(c) > most and len(c) <= more: self.acted |= {'join settle'}
                most = max(most, more)
            if len(c) <= most:
                return
            least = min(c, key=lambda t: (len(c[t]), -t))
            fs = {t: {self.links[i][2] for i in ls} for t, ls in c.items()}
            best = None
            for a in c:
                for b in c:
                    if a != b and not (fs[a] & fs[b]) and not (join and self.two_purchases(c[a], c[b])):
                        k = (len(c[a]), -a, -len(c[b]), b)
                        if best is None or k < best:
                            best = k
            frm, last = (-best[1], best[3]) if best else (least, None)
            for i in reversed(c[frm]):
                l = self.links[i]
                free = [t for t in c if t != frm and l[2] not in fs[t]]
                if join:
                    apart = [t for t in free if not self.two_purchases([i], c[t])]
                    self.acted |= {'join picked' if len(apart) < len(free) else 'join free'}
                    if not apart: self.acted |= {'join FORCED'}
                    free = apart or free
                to = min(free,
                         key=lambda t: (last is None or last != t, -len(c[t]), t))
                self.end(i)
                self.link(l[2], to, l[3])
                last = to

    def went_along(self, conn, ident, t, ended):
        names = {l[3] for l in self.links if l[0] == t and l[4] == ended and l[1] == conn and l[3] != ident}
        return any(self.earlier_name(conn, ident, n) for n in names)

    def withdraw(self, conn, ident, by_live):
        h = self.held(conn, None, ident)
        if h is None:
            return None
        if h[3] is not None:
            if by_live is not True and 'along' in self.o and h[3] != self.now and self.went_along(conn, ident, h[2], h[3]):
                self.end(h[0])
            return None
        live = self.named(self.links[h[0]][2])
        if WORD1 and 'without' not in self.o and 'x-word' not in self.o and live and by_live is not None:
            mine = [l[2] for l in self.links if l[0] == h[2] and l[1] == conn and l[3] == ident and l[4] is None]
            word = [f for f in mine if self.hold[f][-1] == self.tx[h[2]][0]]
            live = any(self.named(f) for f in word or mine)
            if not live: self.acted |= {'word'}
        if by_live is not None and live != by_live:
            return None
        if not live: self.byold.add(h[2])
        for i in self.reports_of(conn, ident, h[2] if live else None):
            self.end(i)
        return h[4]

    def sync(self, conn, removed, sent, place=None):
        """removed: identifiers; sent: (feed, ident, amt). Unknown feeds are refused, as on main."""
        self.begin('sync')
        if place:
            place()
        changed = set()
        for by_live in ((False, True) if 'passes' in self.o else (None,)):
            for d in removed:
                p = self.withdraw(conn, d, by_live)
                if p:
                    changed.add(p)
        held, others = [], []
        for feed, d, amt in sent:
            a = self.account_of(feed)
            if a is None or d in removed:
                continue
            h = self.held(conn, None, d)
            (held if h and h[3] is None else others).append((feed, d, (a, amt)))
        for feed, d, facts in held + others:
            self.place(feed, d, self.held(conn, feed, d), facts, changed)
        for p in sorted(changed):
            self.settle(p)
        self.finish()

    def replace(self, old, new):
        self.swapped |= {old}
        self.line = {**self.line, new: self.line.get(old, ()) + (old,)}      # the feeds before this one, in order
        self.begin('repair')
        for i, a in enumerate(self.acc):
            if a[0] == old:
                self.set_feed(i, new, False)
        self.finish()

    def remove(self, conn):
        self.begin('remove')
        self.conn[conn] = self.now
        for i, l in enumerate(self.links):      # a removed connection can post nothing any more
            if l[1] == conn and l[4] is None and not posted(self.tx[l[0]][1]): self.end(i)
        for i, a in enumerate(self.acc):
            if a[0] and a[0][0] == conn:
                self.acc[i] = (a[0], True)
        self.finish()

    # ---- correction
    def history(self):
        first = {}
        for i, l in enumerate(self.links):
            first.setdefault(l[2], i + 1)
        feeds = sorted(first, key=lambda f: (self.conn[f[0]] is None, self.conn[f[0]] or 0, f[0], first[f]))
        pos = {f: i for i, f in enumerate(feeds)}
        age2 = 'age2' in self.o
        entry_rule = 'entry' in self.o
        since = {}
        live, reports, facts, said, stm, names = {}, {}, {}, {}, [], {}
        namedlog = []
        holder, silent = {}, 'silent' in self.o
        one = 'follow' in self.o
        def own(r):      # of one identifier's reports of a transaction, the word is the one whose account holds the transaction
            if not one: return True
            t = (live.get(r) or left.get(r))[0]
            if holder.get(r[0]) == facts[t][0]: return True
            if not SINGLE: return False
            return not any(q != r and q[0][0] == r[0][0] and q[1] == r[1] and u[0] == t and (STRICT or holder.get(q[0]) == facts[t][0]) for d in (live, left) for q, u in d.items())
        steps, word = [], set()
        cur = None
        for n, e in enumerate(self.ev):
            if e[0] == 'B':
                cur = [e[1], e[2], []]
                steps.append(cur)
            else:
                cur[2].append((n, e))

        def newer(a, b):  # a newer than b
            if a == b:
                return False
            if age2 and a[0] == b[0]:
                def ag(f):
                    s = since.get(f, (0, 0))
                    return (max(first[f], s[0]), s[1] if s[0] >= first[f] else 0)
                return ag(a) > ag(b)
            if silent:
                return a not in had[0] and b in had[0]
            if 'then' in self.o:
                return (a not in had[0], pos[a]) > (b not in had[0], pos[b])
            return pos[a] > pos[b]
        had, named_ever = [set()], set()

        for op, time, evs in steps:
            before, left, changed, begun = {}, {}, set(), set()
            for n, e in evs:
                k = e[0]
                if k == 'L':
                    r = (e[1], e[2])
                    before.setdefault(r, live.get(r))
                    if r in live:
                        reports[live[r][0]].discard(r)
                    live[r] = (e[3], n)
                    reports.setdefault(e[3], set()).add(r)
                elif k == 'E':
                    r = (e[1], e[2])
                    before.setdefault(r, live.get(r))
                    reports.setdefault(e[3], set()).discard(r)
                    left[r] = (e[3], n)
                    if r in live and live[r][0] == e[3]:
                        del live[r]
                elif k == 'T':
                    facts[e[1]] = e[2]
                    changed.add(e[1])
                elif k == 'N':
                    names[e[1]] = e[2]
                elif k == 'H':
                    holder[e[1]] = e[2]
                elif k == 'S':
                    since[e[1]] = e[2]
                    begun.add(e[1])
            namednow = {f for f in names.values() if f}
            namedlog.append((time, namednow))
            before_names = namedlog[-2][1] if len(namedlog) > 1 else set()
            had[0] = {f for f in feeds if self.conn[f[0]] is not None and self.conn[f[0]] < time or not self.o & {'narrow', 'strict'} and f in named_ever and f not in before_names}
            named_ever |= namednow
            touched = set()
            if age2:
                touched |= {r for r in said if r[0] in begun}
            if op == 'sync':
                touched |= set(before)
                for t in changed:
                    touched |= reports.get(t, set())
            if not touched:
                continue
            for r in sorted(touched, key=lambda r: (pos[r[0]], r[1])):
                lv = live.get(r)
                short = 'short' in self.o      # 329's short form: a report says something only in the account that holds the transaction
                if lv is None and r not in left or not own(r) and (short or lv or not ENDED or any(q[0][0] == r[0][0] and q[1] == r[1] for q in live)):
                    continue
                dumb = DUMB and 'x-dumb' not in self.o and op == 'sync' and self.conn[r[0][0]] is not None and self.conn[r[0][0]] < time      # a removed connection says nothing
                t = lv[0] if lv else left[r][0]
                skip = not short and 'moved' in self.o and not one and r[0] not in had[0] and lv is not None and facts[t][0] != holder.get(r[0])
                if not short and (lv or not entry_rule):
                    skip = skip or any(own(q) and newer(q[0], r[0]) for q in reports.get(t, ()))
                if not skip and not short:
                    for q, (u, en) in left.items():
                        if u == t and own(q) and (newer(q[0], r[0]) or ENDED and not own(r) and q[0] not in had[0]) and (not entry_rule or lv or en < left[r][1]):
                            skip = True
                            break
                if skip:
                    continue
                f = facts[t][1] if lv else None
                key, val = ((r[0][0], r[1]), (r[0], f)) if silent else (r, f)
                if (key not in said and f is not None) or (key in said and said[key] != val) if silent else said.get(r) != f:
                    if dumb:
                        self.acted |= {'dumb'}
                        continue
                    said[key] = val
                    stm.append((time, r[0], r[1], f, r[0] in namednow))
                    if own(r): word.add((time, r[0], r[1]))
        self._namedlog = namedlog; self._word = word

        def unnamed(feed, when):
            """Named earlier, and not any more at batch `when`."""
            was = now = False
            for time, s in namedlog:
                if time <= when:
                    now = feed in s
                    was |= now
            return was and not now
        order = feeds
        if age2:
            import functools
            order = sorted(feeds, key=functools.cmp_to_key(lambda a, b: 1 if newer(a, b) else -1))
        return dict(feeds=order, stm=stm, live=live, unnamed=unnamed)

    swapped = frozenset(); side = frozenset(); line = {}; acted = frozenset()
    def can_correct(self, feed, to):
        """The refusals of correct_account; the bank is one."""
        h = self.hold[feed][-1]
        live = self.named(feed) and self.conn[feed[0]] is None
        if to is None:
            alone = all(o == feed or x[-1] != h for o, x in self.hold.items())
            others = any(self.tx[l[0]][0] == h and l[2] != feed for l in self.links)
            return not (alone and not others)
        if to == h:
            return False
        if REFUSE == 2 and any(x[-1] == to and frozenset((o, feed)) in self.side for o, x in self.hold.items()):
            return False      # the bank listed them side by side at some time, also when one was replaced since
        if REFUSE and feed not in self.swapped and any(x[-1] == to and o != feed and o[0] == feed[0] and o not in self.swapped for o, x in self.hold.items()):
            return False      # two feeds of one connection, neither replaced: the bank listed two accounts
        return not (live and self.reported(to))

    def correct(self, feed, to):
        frm = self.hold[feed][-1]
        his = self.history()
        named = self.named(feed) and self.account_of(feed) == frm
        removed = self.conn[feed[0]] is not None
        self.begin('correct')
        if to is None:
            if named:
                self.set_feed(frm, None, True)
            to = self.new_account(None, not (named and not removed))
            if named:
                self.set_feed(to, feed, removed)
        elif named:
            rep = self.reported(to)
            self.set_feed(frm, None, True)
            if not rep:
                self.set_feed(to, feed, removed)
        self.give(feed, to)
        self.replaying = his
        self.replay(feed, frm, to, his)
        self.replaying = None
        self.finish_correct()
        return to

    def finish_correct(self):
        # a correction moves a named feed within one batch: no new naming, but a feed named first time counts as known
        for a in self.acc:
            if a[0] and a[0] not in self.since:
                self.since[a[0]] = (0, 0)

    def twice(self, feed, to):
        """Whether a correction of `feed` says again the statements of a feed that was replaced twice or more, or came back."""
        lines = [{f} | set(old) for f, old in self.line.items() if len(old) > 1]
        if not lines:
            return False
        at = {f: to if f == feed else h[-1] for f, h in self.hold.items()}
        pair = self.pair(at, {self.hold[feed][-1], to}, self.history()['stm'], {'closed'})
        return any(at.get(f) in pair for l in lines for f in l if f in at)

    @staticmethod
    def pair(at, pair, stm, o):
        while o & {'hop', 'closed'}:
            by = {}
            for s in stm:
                by.setdefault((s[1][0], s[2]), set()).add(at[s[1]])
            more = pair.union(*(a for a in by.values() if a & pair))
            if more == pair:
                break
            pair = more
            if 'hop' in o:
                break
        return pair

    def replay(self, feed, frm, to, his):
        at = {f: to if f == feed else self.hold.get(f, (None,))[-1] for f in his['feeds']}
        pair = self.pair(at, {frm, to} | (set(at.values()) if 'ref' in self.o else set()), his['stm'], self.o)
        wide = bool(self.o & {'hop', 'closed', 'ref'})
        acct = {}
        for f in his['feeds']:
            h = to if f == feed else self.hold.get(f, (None,))[-1]
            acct[f] = h if h in pair else None
        last = {}
        for s in his['stm']:
            last[(s[1][0], s[2])] = s[1]

        def moves(f, d):
            return acct.get(f) is not None and (wide or (f[0], d) in last and acct[last[(f[0], d)]] is not None)
        touched = set()
        start = len(self.links)
        for f, d in sorted(his['live']):
            if moves(f, d) or 'endall' in self.o and (f[0], d) in last and acct[last[(f[0], d)]] is not None:
                h = self.held(f[0], f, d)
                if h and h[1] and h[3] is None:
                    self.end(h[0])
                    touched.add(h[4])
        now = self.now
        said = [s for s in his['stm'] if moves(s[1], s[2])]
        if 'nopend' in self.o: said = [s for s in said if s[3] is None or posted(s[3])]      # the fault: a pending statement is not said again
        if (ONCE or COUNT) and 'without' not in self.o:      # the bank withdraws an identifier once in an update: under the feed an account still names, when one of its reports has such a feed
            kept = said
            if ONCE == 4:      # as 329 - 412 ranks them: named and holds, named, neither
                rank = lambda s: (2 if s[:3] in self._word else 1) if s[4] else 0
                best = {}
                for s in said:
                    if s[3] is None: best[(s[0], s[1][0], s[2])] = max(rank(s), best.get((s[0], s[1][0], s[2]), 0))
                kept = [s for s in said if s[3] is not None or rank(s) == best[(s[0], s[1][0], s[2])]]
            for speaks in ((lambda s: s[:3] in self._word), (lambda s: s[4]))[{0: slice(0, 2), 2: slice(0, 2), 3: slice(0, 1), 4: slice(0, 0)}.get(ONCE, slice(1, 2))]:     # 2: first the word, whose account held the transaction; 3: only that
                spoke = {(s[0], s[1][0], s[2]) for s in kept if s[3] is None and speaks(s)}
                kept = [s for s in kept if s[3] is not None or speaks(s) or (s[0], s[1][0], s[2]) not in spoke]
            gone = [s for s in said if s not in kept]
            if gone:      # what the merged withdrawals held, for the counts only
                key = {(s[0], s[1][0], s[2]) for s in gone}; fs = [f for f in {s[1] for s in gone}]
                self.merged |= {'any'}
                if any(len({acct.get(s[1], self.hold[s[1]][-1]) for s in said if (s[0], s[1][0], s[2]) == k}) > 1 for k in key): self.merged |= {'its feeds in two accounts'}
                txs = {l[0] for l in self.links if (l[1], l[3]) in {(c, d) for _, c, d in key}}; amounts = {self.tx[t][1] for t in txs}
                if any(l[0] not in txs and self.tx[l[0]][1] in amounts and self.gone(l[2], True) and l[2] in fs for l in self.links): self.merged |= {'an equal purchase of the silent feed'}
                if any(s[3] is not None and s[0] in {k[0] for k in key} for s in said): self.merged |= {'a new report in the same update'}
            if kept != said: self.acted |= {'once'}
            if ONCE and 'x-once' not in self.o: said = kept
        if 'f-silent' in self.o: said = [s for s in said if s[4]]      # the deliberate fault: a silent feed says nothing
        if 'f-less' in self.o:      # the deliberate fault: the newest report with an amount is not said again
            at = max((i for i, s in enumerate(said) if s[3] is not None), default=None)
            said = [s for i, s in enumerate(said) if i != at]
        groups = []
        if 'chunk' in self.o:
            for s in said:
                if groups and (groups[-1][0][0], groups[-1][0][1]) == (s[0], s[1]):
                    groups[-1].append(s)
                else:
                    groups.append([s])
        elif 'batch' in self.o:
            for s in said:
                if groups and groups[-1][0][0] == s[0]:
                    groups[-1].append(s)
                else:
                    groups.append([s])
        else:
            for f in his['feeds']:
                g = None
                for s in said:
                    if s[1] == f:
                        if g and g[0][0] == s[0]:
                            g.append(s)
                        else:
                            g = [s]
                            groups.append(g)
        for g in groups:
            self.now = g[0][0]
            self.say_again(g, acct, start, touched)
        self.now = now
        for i, l in enumerate(self.links):      # the removal ended these, and no sync said so
            if l[4] is None and i >= start and (l[2], l[3]) not in his['live'] and not posted(self.tx[l[0]][1]): self.end(i)
        for p in sorted(touched):
            self.settle(p)

    def say_again(self, group, acct, start, touched):
        changed, held, others = set(), [], []
        rem = [s for s in group if s[3] is None]
        if 'passes' in self.o and 'batch' in self.o:
            rem.sort(key=lambda s: s[4])
        for time, f, d, amt, live in rem:
            h = self.held(f[0], None, d)
            if h and h[3] is None:
                if not live: self.byold.add(h[2])
                for i in self.reports_of(f[0], d, h[2] if live else None):
                    self.end(i)
                changed.add(h[4])
            elif OWNEND and 'without' not in self.o and 'x-ownend' not in self.o and h and not live and h[0] >= start and h[3] != self.now and self.went_along(f[0], d, h[2], h[3]):
                self.acted |= {'ownend'}
                self.end(h[0])
        for time, f, d, amt, live in group:
            if amt is None:
                continue
            h = self.held(f[0], None, d)
            (held if h and h[3] is None else others).append((f, d, (acct[f], amt)))
        for f, d, facts in held + others:
            h = self.held(f[0], f, d)
            if h and h[3] is not None and h[0] < start:
                h = None
            e = self.earlier(f, d, facts) if h is None else None
            if e is not None:
                changed.add(facts)
                self.link(f, e[2], d)
                self.update(e, facts)
            else:
                self.place(f, d, h, facts, changed)
        for p in sorted(changed):
            self.settle(p)
        touched |= changed

    def earlier(self, feed, ident, facts):
        rows = {}
        for i, l in enumerate(self.links):
            if l[2] == feed and l[3] == ident:
                rows[l[0]] = i
        rows = sorted(rows.items(), key=lambda x: -x[1])
        for t, i in rows:
            if self.tx[t] == facts and not self.has_live(feed, t):
                return (i, True, t, None, self.tx[t])
        m = self.matching(feed, [], facts)
        if m is not None and self.counted(m):
            return None
        c = []
        for t, i in rows:
            if not any(l[0] == t and (l[4] is None or l[1] != feed[0]) for l in self.links):
                c.append((self.tx[t][0] != facts[0], -i, t, i))
        if not c:
            return None
        _, _, t, i = min(c)
        return (i, True, t, None, self.tx[t])

    # ---- totals
    def totals(self):
        s = Counter()
        for t, (a, amt) in enumerate(self.tx):
            if self.counted(t) and posted(amt):
                s[a] += amt
                if 'f-twice' in self.o and any(l[0] == t and self.conn[l[1]] is not None for l in self.links): s[a] += amt      # the deliberate fault: a purchase that a removed connection reported counts twice
        return s
