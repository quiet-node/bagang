# ADR-0006: Duplicate removal by identifier, then by count

- **Status:** Accepted
- **Date:** 2026-12-01

## Context

Version 1 succeeds only if every bank transaction appears exactly once. The same transaction can reach the engine more than once: a provider sends it again, a bank file overlaps a provider sync, or two bank files cover the same days.

Sources do not share identifiers. A provider assigns its own, an OFX file carries the bank's, and a CSV file carries none. Many real purchases share an amount, such as a daily coffee or a transit fare, so the amount alone cannot tell a copy from a second purchase.

Established tools were checked on 2026-12-01. YNAB identifies an imported transaction by amount, date, and an occurrence counter, and skips imports with the exact same date and amount. Actual Budget checks the bank identifier first and then updates the matched transaction. GnuCash stores the bank file identifier on the transaction to recognize a repeated import.

## Decision

1. **A known identifier decides first.** When an arriving transaction carries a source identifier the engine already holds, it is the same transaction. The engine updates it and adds nothing.
2. **Otherwise the engine matches by amount and date within one account.** An arriving transaction is compared with the transactions already held for the same account that came from a different source. Amount and date must both be equal.
3. **Each provider connection is one source, and each file import is its own source.** Two overlapping files from the same bank are therefore matched like any other pair of sources. Every file import names the account it belongs to, because a CSV file does not.
4. **There is no date window.** A window could link a new purchase to an older one of the same amount and lose a transaction silently. A missed match produces a visible duplicate instead, which can be repaired.
5. **A match links; it does not discard.** No new transaction is added. The existing transaction keeps its category and stores the identifiers from both sources, so later updates from either source find it. Links are journaled like any other change.
6. **Matching is by count.** A transaction already linked to a source is never matched to a second copy from that source. Two real purchases with the same amount on the same day stay two.
7. **The rule applies in both directions.** It covers a bank file imported after a provider sync and a provider sync after a file import.
8. **Each import and sync reports its result.** The report states how many transactions were added and how many were linked.
9. **The owner can repair a duplicate the engine did not match.** A server-only command marks one transaction as a duplicate of another. The row is kept but no longer counted, the two are linked, and the change is journaled and can be undone. Agents are offered no such operation, so an agent cannot hide spending.

## Alternatives considered

- **Provider identifiers alone.** They do not carry across sources, and CSV files have none.
- **A date window of a few days.** It tolerates sources that report different dates, but it can absorb a real purchase at the edge of a file without any sign.
- **Matching on the merchant description.** Descriptions differ between sources and may be truncated.
- **Skipping a matched copy without linking it.** The engine could not tell which transactions were already matched, so a later purchase of the same amount would be skipped, and later provider updates could not find the transaction.
- **A review list of possible duplicates, or a merge operation for agents.** More surface than a single household needs before the rate of missed matches is measured.

## Consequences

- When two sources report different dates for one transaction, a visible duplicate results and the owner repairs it.
- Each transaction stores one identifier per source that supplied it.
- Duplicate removal needs no agent and no network access.

## Open items

- How often sources report different dates for the same transaction. This is measured on real data, and the rule is widened only on that evidence.
- Whether a posted transaction that replaces a pending one is matched again against other sources, for the case where the amount changed between the two.
