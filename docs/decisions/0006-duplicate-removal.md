# ADR-0006: Duplicate removal by identifier, then by count

- **Status:** Accepted
- **Date:** 2026-12-01
- **Amended:** 2026-12-06, matching on the signed amount and the posted date, pending transactions never matched, a removal ending only that source's link, a matched transaction keeping its category, skipped transactions reported, the duplicate mark kept against a counted transaction and undone only by an owner command, a file import as one transaction, the order when a posted transaction replaces a pending one ([foundation audit](../audit/2026-12-06-foundation-audit.md))
- **Amended:** 2026-12-11, the copies of one purchase that each source reports kept nested: a match takes the transaction the most live sources report, a connection can link again a transaction it removed, and a removal that another source still reports moves the connection's link from a copy fewer sources report, carrying the copy's category once the update's categories are set ([#144](https://github.com/quiet-node/bagang/issues/144))

## Context

Version 1 succeeds only if every bank transaction appears exactly once. The same transaction can reach the engine more than once: a provider sends it again, a bank file overlaps a provider sync, or two bank files cover the same days.

Sources do not share identifiers. A provider assigns its own, an OFX file carries the bank's, and a CSV file carries none. Many real purchases share an amount, such as a daily coffee or a transit fare, so the amount alone cannot tell a copy from a second purchase.

Established tools were checked on 2026-12-01. YNAB identifies an imported transaction by amount, date, and an occurrence counter, and skips imports with the exact same date and amount. Actual Budget checks the bank identifier first and then updates the matched transaction. GnuCash stores the bank file identifier on the transaction to recognize a repeated import.

The transactions, their sources, and the links between them are part of the data model in [ADR-0023](0023-data-model-and-money-rules.md). File import is set in [ADR-0024](0024-file-import.md).

## Decision

1. **A known identifier decides first.** When an arriving transaction carries a source identifier the engine already holds, it is the same transaction. The engine updates it and adds nothing.
2. **Otherwise the engine matches by amount and posted date within one account.** An arriving posted transaction is compared with the posted transactions already held for the same account that are not marked as duplicates, whatever their links. A transaction that no live source still reports can therefore be matched, and the new link counts it again ([ADR-0023](0023-data-model-and-money-rules.md) decisions 5 and 29). The amount is compared after each source has been mapped to the engine's sign rule, where a positive amount means money left the account ([ADR-0023](0023-data-model-and-money-rules.md)). The date is the date the bank posted the transaction. Amount and date must both be equal. Among the candidates, the transaction the most live sources report is taken first, then the oldest. The copies of one purchase that each source reports then stay nested, one inside the other, so as many are counted as the live source that reports the most of them.
3. **Each provider connection is one source, and each file import is its own source.** Two overlapping files from the same bank are therefore matched like any other pair of sources. Every file import names the account it belongs to, because a CSV file does not ([ADR-0024](0024-file-import.md)).
4. **There is no date window.** A window could link a new purchase to an older one of the same amount and lose a transaction silently. A missed match produces a visible duplicate instead, which can be repaired.
5. **A match links; it does not discard.** No new transaction is added. The existing transaction keeps its category and stores the identifiers from both sources, so later updates from either source find it. Links are journaled like any other change.
6. **Matching is by count.** A transaction with a live link to a source is never matched to a second copy from that source. Two real purchases with the same amount on the same day stay two. A transaction whose link a provider connection removed can be matched by that connection again, so a purchase the provider sends again under a new identifier, or under the identifier it removed, links to the transaction held and keeps its category. A removed identifier that comes back is matched like a new one; when no other transaction matches, its own link is live again.
7. **The rule applies in both directions.** It covers a bank file imported after a provider sync and a provider sync after a file import.
8. **Each import and sync reports its result.** The report states how many transactions were added, how many were linked, and how many were skipped ([ADR-0013](0013-bank-client-and-connecting-a-bank.md), [ADR-0024](0024-file-import.md)).
9. **The owner can repair a duplicate the engine did not match.** An owner command marks one transaction as a duplicate of another. The transaction kept must be counted ([ADR-0023](0023-data-model-and-money-rules.md) decision 29), or the command is refused. The duplicate's row is kept but no longer counted, the two are linked, and the change is journaled. Only an owner command can undo the mark ([ADR-0003](0003-change-journal-and-undo.md)). Agents are offered no such operation, so an agent cannot remove a transaction from the record. A transaction an agent classifies as a transfer is still shown, in the transfer line of the overview.
10. **Pending transactions are never matched across sources.** A pending transaction is stored and can be classified, but it is not counted in spending and takes no part in matching. The engine links it to its posted version through the provider's own pending identifier, in the same write transaction as the update ([ADR-0013](0013-bank-client-and-connecting-a-bank.md)). The posted version is matched like any other posted transaction, by its own amount and posted date. When it is linked to a transaction the engine already holds, that transaction keeps its category, and the category of the pending version fills it only when it has none. When the posted version is added as a new transaction, it takes the pending version's category. Rules run only for a posted transaction that still has no category ([ADR-0023](0023-data-model-and-money-rules.md) decision 28).
11. **A removal by one source ends that source's link.** The transaction stops being counted only when no live link remains ([ADR-0023](0023-data-model-and-money-rules.md) decisions 5 and 29). The row and its links are kept ([ADR-0003](0003-change-journal-and-undo.md) decision 3), and a duplicate mark is unchanged. When another live source still reports the removed transaction, and the connection still reports another copy of the same purchase that fewer other live sources report, the connection's link to that copy ends and a new link with its identifier joins the removed transaction, in the same write transaction. The removed transaction stays counted, the copy stops being counted, and the purchase is counted once. The transaction that stays keeps its category; when it has none, it takes the copy's category, journaled with the batch or rule that set it, so undoing that batch or rule reaches it too, as for a pending transaction ([ADR-0023](0023-data-model-and-money-rules.md) decision 28). The copy's category is taken last in the update, after the pending categories have carried over and the rules have run, so a category the same update gives the copy reaches the transaction that stays. An undo follows a category through every transaction it carried over to, so a category carried from a pending transaction to its posted version and then to the transaction that stays is undone in all three. The copy keeps its own category.
12. **A file import is matched and stored in one write transaction.** If any row of the file cannot be read, the whole file is refused and the report names the rows ([ADR-0024](0024-file-import.md)). A provider update is applied the same way, in one write transaction with its bookmark ([ADR-0013](0013-bank-client-and-connecting-a-bank.md)).

## Alternatives considered

- **Provider identifiers alone.** They do not carry across sources, and CSV files have none.
- **A date window of a few days.** It tolerates sources that report different dates, but it can absorb a real purchase at the edge of a file without any sign.
- **Matching on the merchant description.** Descriptions differ between sources and may be truncated.
- **Skipping a matched copy without linking it.** The engine could not tell which transactions were already matched, so a later purchase of the same amount would be skipped, and later provider updates could not find the transaction.
- **A review list of possible duplicates, or a merge operation for agents.** More surface than a single household needs before the rate of missed matches is measured.
- **Matching pending transactions as well.** The amount can change when a pending transaction posts, and a pending transaction is not counted, so matching it adds a wrong link for no gain.
- **A removal by the provider stops counting the transaction, whatever other source supplied it.** Removal is a state of one source's link, not of the transaction. A transaction that another live source still reports is real, and the one rule for what is counted keeps it ([ADR-0023](0023-data-model-and-money-rules.md) decision 29).
- **Marking the extra copy as a duplicate when a removal leaves a purchase counted twice.** A mark is the owner's repair (decision 9), and a link on a marked transaction no longer counts, so the total would fall below a live source once the other source went away.
- **A connection never links again a transaction it removed.** A purchase the provider sends again under a new identifier would add a second row beside one another source still reports, counted twice and without the category already given.
- **Never matching an excluded transaction.** Exclusion is a state of a source, not of the transaction. A later source that reports the same purchase adds a second row that starts without the category already given, instead of counting the held one again.

## Consequences

- When two sources report different dates for one transaction, a visible duplicate results and the owner repairs it.
- Until the provider posts a purchase, its pending copy can sit beside the same purchase from a bank file. The pending copy is not counted, so the totals are not doubled.
- Each transaction stores one identifier per source that supplied it.
- Duplicate removal needs no agent and no network access.
- When a removal leaves two copies that were classified differently, only the category of the copy that stays is counted. The other copy keeps its category and leaves the totals.

## Open items

- How often sources report different dates for the same transaction. This is measured on real data, and the rule is widened only on that evidence.
