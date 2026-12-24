"""Lower limits for the totals of one history, from the events, the owner's answers and the records.

A report is the last word of a connection about one transaction identifier. It stands from the
moment it is sent until its own connection withdraws it, sends it with other facts, or an update
withdraws and sends it at once (the removal wins, 0006 no. 6). A removed connection and a replaced
identifier are no longer read, but their reports stand (0006 no. 16, 0013 no. 13).

Reports with the same stored account and amount form a group: Bagang cannot tell them apart.

FORCED COUNT of a group: the most purchases that one source reports there (0006 no. 11). A source is
a feed. A feed also stands for an identifier that older and newer feeds of its connection sent, and
for one it sent itself that has moved on, because such identifiers are two purchases (0006 no. 14).

The three limits, group by group:
  live  the most that one feed that is still read reports in the group.
  real  the real purchases with a standing report in the group, at the amount they have now, in a
        stored account where the answers place their real account; never more than the forced count.
  sum   the real purchases with a standing report at the amount they have now, in any account, each
        once; never more than the forced counts of all accounts together.

The exceptions, where a real purchase was reported and a limit does not claim it:
  look-alike    Equal purchases reported by different sources count once (0006 no. 2 and 11).
                Connection 1 sends p at 100 and is removed, connection 2 sends q at 100: 100.
                A changed purchase takes along only the reports of removed connections and earlier
                names. Whether it takes one of a replaced identifier of another connection that is
                still read is a doubt, so such a report is not claimed at the new amount.
  side-by-side  The same for two feeds of one connection whose real accounts share a stored account.
                P1 sends p at 100, P2 sends q at 100, both in account 0: 100. A doubt: 0006 no. 3
                makes each feed a source, no. 14 can be read as "two purchases", which gives 200.
  ended         When a feed that is read withdraws or changes a purchase, one equal report of each
                source that is no longer read ends or moves with it (0006 no. 11 and 14), and it can
                be the report of another purchase. Connection 1 sends p at 100 and is removed,
                connection 2 sends q at 100 and withdraws it: 0. It does not apply when the
                identifier comes back, nor when the bank sends one of the older reports again
                (0006 no. 11, "An ambiguous case"). A withdrawal under a replaced identifier ends
                only its own report.
  withdrawn     The bank withdrew every report of a purchase that is real.
                P1 sends p at 100, then withdraws it, p is still real: 0.
  misplaced     A purchase stands only in a stored account that is not its place, because the bank
                moved it and nobody has reported that yet. Only "sum" claims it.
                Connection 1 sends p in X and is removed, the bank moves p to Y: account of Y 0, sum 100.
"""

PENDING = 1_000_000

# The fields of a report. The group is (stored account, amount), None while pending.
WITHDRAWN = False
CONN, FEED, PURCHASE, GROUP, SENT, OLDEST, NEWEST, STEP = range(8)


def _two_purchases(a, b):
    """Two identifiers of one connection of which neither can be an earlier name of the other."""
    return (not a[SENT].isdisjoint(b[SENT])
            or (a[OLDEST] < b[NEWEST] and b[OLDEST] < a[NEWEST]))


def _leave(report, reports, listed, step, losses):
    """A feed that is read takes `report` out of its group. Note what can end or move with it.

    A loss is (report, group, connection, older reports of which one is hit, step, carried).
    `carried` is the feed of these reports when one of them surely shared the purchase's copy.
    """
    group, conn = report[GROUP], report[CONN]
    older = {}
    size = {}
    for other in reports.values():
        if other[GROUP] != group:
            continue
        source = other[CONN]
        if other is not report and other[FEED] not in listed:
            key = (source, True)
            if source != conn or not _two_purchases(other, report):
                older.setdefault(source, []).append(other)
        else:
            key = (source, False)
        size[key] = size.get(key, 0) + 1
    if not older:
        return
    most = max(size.values())
    first = not any(loss[1] == group for loss in losses)
    read = {feed[0] for feed in listed}
    for source, hit in older.items():
        feed = hit[0][FEED]
        # Only a removed connection's report and an earlier name surely follow a change (no. 14).
        follows = source not in read or source == conn and all(r[NEWEST] < report[OLDEST] for r in hit)
        sure = follows and first and len(hit) == most and all(r[FEED] == feed for r in hit)
        losses.append((report, group, source, hit, step, feed if sure else None))


def _read(h):
    """Replay the events: the reports, the feeds still read, feed ages, real accounts, losses."""
    stored = {(c, f): s for c, f, s in h["answers"]}
    reports, listed, age, owner, losses = {}, set(), {}, {}, []
    step = 0
    for event in h["events"]:
        step += 1
        kind, conn = event[0], event[1]
        if kind == "sync":
            gone = {t for t, _ in event[2]}
            for t, _ in event[2]:
                report = reports.get((conn, t))
                if report and report[GROUP]:
                    if report[FEED] in listed:
                        _leave(report, reports, listed, step, losses)
                if report:
                    report[GROUP] = WITHDRAWN
            step += 1  # an update applies its removals first
            for f, t, purchase, amount in event[3]:
                if t in gone:
                    continue
                feed = (conn, f)
                group = (stored[feed], amount) if amount < PENDING else None
                born = age[feed]
                report = reports.get((conn, t))
                if report is None:
                    reports[conn, t] = [conn, feed, purchase, group, {feed}, born, born, step]
                    continue
                if report[GROUP] and report[GROUP] != group:
                    _leave(report, reports, listed, step, losses)
                report[FEED], report[PURCHASE], report[GROUP] = feed, purchase, group
                report[STEP] = step
                report[SENT].add(feed)
                report[OLDEST] = min(report[OLDEST], born)
                report[NEWEST] = max(report[NEWEST], born)
        elif kind == "connect":
            for f, account in event[2]:
                feed = (conn, f)
                listed.add(feed)
                age[feed] = step
                owner[feed] = account
        elif kind == "replace":
            old, new = (conn, event[2]), (conn, event[3])
            listed.discard(old)
            listed.add(new)
            age.setdefault(new, step)
            owner[new] = owner[old]
        else:
            listed = {feed for feed in listed if feed[0] != conn}
    return stored, reports, listed, age, owner, losses


def _standing_losses(losses):
    """Per group the losses that were not undone, and the older reports that moved into it."""
    lost, joined = {}, {}
    for loss in losses:
        report, group, _, hit, step, _ = loss
        back = report[GROUP] == group or any(r[STEP] > step and r[GROUP] == group for r in hit)
        if not back:
            lost.setdefault(group, []).append(loss)
    touched = {loss[1] for loss in losses}
    carried = set()
    for report, group, source, _, _, feed in losses:
        now = report[GROUP]
        if feed and now and now != group and now not in touched and (id(report), source) not in carried:
            carried.add((id(report), source))
            joined.setdefault(now, []).append(feed)
    return lost, joined


def _forced(members, age, lost, joined):
    """The most purchases one source reports among the standing reports of a group."""
    by_conn = {}
    for report in members:
        by_conn.setdefault(report[CONN], []).append(report)
    best = 0
    for reports in by_conn.values():
        for feed in set().union(*(r[SENT] for r in reports)):
            born = age[feed]
            said = [r for r in reports if feed in r[SENT] or r[OLDEST] < born < r[NEWEST]]
            count = max(0, len(said) - _hits(said, lost)) + joined.count(feed)
            best = max(best, count)
    return best


def _hits(said, lost):
    return sum(1 for loss in lost if any(r is s for r in loss[3] for s in said))


def _why(members, age, lost, joined, owner, wanted, forced):
    """The exceptions that keep a group's forced count below the real purchases in it."""
    reasons = []
    whole = _forced(members, age, [], joined) if lost else forced
    if whole > forced:
        reasons.append("ended")
    if wanted > whole:
        purchases, accounts = {}, {}
        for r in members:
            purchases.setdefault(r[CONN], set()).add(r[PURCHASE])
            accounts.setdefault(r[CONN], set()).add(owner[r[FEED]])
        side = any(len(purchases[c]) > whole and len(accounts[c]) > 1 for c in accounts)
        reasons.append("side-by-side" if side else "look-alike")
    return reasons


def least(h):
    """The lowest total each limit allows, and the exceptions that were used."""
    stored, reports, listed, age, owner, losses = _read(h)
    lost, joined = _standing_losses(losses) if losses else ({}, {})
    place = {(owner[feed], s) for feed, s in stored.items() if feed in owner}
    truth = h["real"]
    accounts = {s: {"real": 0, "live": 0} for s in range(h["accounts"])}
    notes = []

    groups = {}
    for report in reports.values():
        if report[GROUP]:
            groups.setdefault(report[GROUP], []).append(report)

    # Per amount: the real purchases that stand anywhere, and the forced counts of all accounts.
    standing, room, placed = {}, {}, set()
    for group, members in groups.items():
        s, amount = group
        gone, came = lost.get(group, ()), joined.get(group, ())
        if len(members) == 1 and not gone and not came:
            forced = 1
        else:
            forced = _forced(members, age, gone, came)
        live = {}
        here = set()
        for r in members:
            if r[FEED] in listed:
                live.setdefault(r[FEED], []).append(r)
            account, now = truth[r[PURCHASE]]
            if now == amount:
                standing.setdefault(amount, set()).add(r[PURCHASE])
                if (account, s) in place:
                    here.add(r[PURCHASE])
        placed |= here
        room[amount] = room.get(amount, 0) + forced
        limits = accounts[s]
        if live:
            limits["live"] += amount * max(len(said) - (_hits(said, gone) if gone else 0)
                                           for said in live.values())
        limits["real"] += amount * min(len(here), forced)
        if len(here) > forced:
            for reason in _why(members, age, gone, came, owner, len(here), forced):
                notes.append(f"{reason}: account {s}, amount {amount}, "
                             f"{len(here)} real, {forced} forced")

    total = 0
    for amount, purchases in standing.items():
        total += amount * min(len(purchases), room[amount])
        for p in purchases - placed:
            notes.append(f"misplaced: {p}, amount {amount}")
    for p, (_, now) in truth.items():
        if now is None or now >= PENDING or p in standing.get(now, ()):
            continue
        said = [r for r in reports.values() if r[PURCHASE] == p]
        if said and all(r[GROUP] is WITHDRAWN for r in said) and any(
                row[2] == p and row[3] == now
                for e in h["events"] if e[0] == "sync" for row in e[3]):
            notes.append(f"withdrawn: {p}, amount {now}")
    return {"accounts": accounts, "sum": total, "notes": notes}


def check(h, totals):
    """Every limit that `totals` breaks, as [limit, account or None, total, least]."""
    limits = least(h)
    low = []
    for s, account in limits["accounts"].items():
        for name in ("real", "live"):
            if totals.get(s, 0) < account[name]:
                low.append([name, s, totals.get(s, 0), account[name]])
    if sum(totals.values()) < limits["sum"]:
        low.append(["sum", None, sum(totals.values()), limits["sum"]])
    return low
