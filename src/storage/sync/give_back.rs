//! What the undo of an exclusion of an import gives back (ADR-0006 decision 17): the feeds' links and the categories that settling moved, whatever the order in which several exclusions are undone.

use super::{ConnectionId, Feed, LinkId, TransactionId};
use crate::storage::StorageError;
use crate::storage::imports::ImportId;
use crate::storage::journal::{BatchId, Journal};
use crate::storage::undo::{Carried, parse_category};
use rusqlite::{OptionalExtension, params};
use std::collections::{BTreeMap, BTreeSet};

/// Every journal entry from the batch ?1 on that names a provider link, a bank fact or a category, in the order written, read in one pass. Each comes with whether its batch is one that settles for another reason than an exclusion, such as a sync or an import, and whether that batch no longer stands: ?2, the exclusion being undone, an exclusion undone before, or the undo of one.
const ENTRIES: &str = "
    SELECT batches.operation NOT IN ('exclude_import', 'undo'),
        batches.id = ?2
            OR (batches.operation = 'exclude_import' AND batches.undone_by_batch_id IS NOT NULL)
            OR batches.id IN (
                SELECT undone_by_batch_id FROM batches
                WHERE operation = 'exclude_import' AND undone_by_batch_id IS NOT NULL
            ),
        entries.transaction_id, entries.field, entries.new_value, json_extract(entries.new_value, '$.carried_from'),
        links.transaction_id, links.id, links.provider_connection_id, links.provider_account, links.source_identifier,
        batches.id = ?2
    FROM journal_entries AS entries
    JOIN batches ON batches.id = entries.batch_id
    LEFT JOIN transaction_links AS links ON links.id = entries.transaction_link_id
    WHERE entries.batch_id >= ?1
        AND (links.provider_connection_id IS NOT NULL
            OR (entries.transaction_id IS NOT NULL
                AND entries.field IN ('account', 'amount', 'posted_date', 'authorized_date', 'description', 'state', 'category')))
    ORDER BY entries.batch_id, entries.id";

/// A purchase as one feed names it: the connection, its account and the identifier.
type Reported = (ConnectionId, String, String);

/// Where exclusions that no longer stand, and their undos, moved the link of one purchase away from, since the bank last changed it.
#[derive(Default)]
struct Moves {
    /// The transactions the link was on, in order: the first is where it was before, the last is where it is.
    transactions: Vec<TransactionId>,
    live: Option<LinkId>,
}

/// What settling moved since the first exclusion the undo of `target` has to look behind.
#[derive(Default)]
pub(in crate::storage) struct Settled {
    links: BTreeMap<Reported, Moves>,
    /// The purchases of `links` whose link was on each transaction.
    on: BTreeMap<TransactionId, Vec<Reported>>,
    /// The categories that batches which no longer stand carried over, by the transaction that got each.
    pub(in crate::storage) carried: BTreeMap<TransactionId, Carried>,
}

impl Settled {
    /// Leaves the link of `reported` where it is, because the bank changed the purchase, because it reported a purchase anew on the transaction the link is on now, or because another link of its feed has the place it would move back to, and with it every link that shares a transaction with it: moving one of those back could part the older report of a purchase from the newer one, or bring back a purchase or an amount the bank no longer reports, or a second link of one feed.
    fn stays(&mut self, reported: &Reported) {
        let moves = self.links.remove(reported).unwrap_or_default();
        for transaction in moves.transactions {
            self.corrected(transaction);
        }
    }

    /// Leaves every link that was on `transaction` where it is, because the bank changed a fact of it, and every link that shares a transaction with one of those.
    fn corrected(&mut self, transaction: TransactionId) {
        let mut changed = vec![transaction];
        while let Some(on) = changed.pop() {
            for reported in self.on.remove(&on).unwrap_or_default() {
                if self
                    .links
                    .get(&reported)
                    .is_some_and(|moves| moves.transactions.contains(&on))
                    && let Some(moves) = self.links.remove(&reported)
                {
                    changed.extend(moves.transactions);
                }
            }
        }
    }

    /// Leaves every link that is on `transaction` now where it is, because the bank reported a purchase there anew: such a link is an older report of that purchase, and a later correction or withdrawal has to reach both.
    fn reported_anew(&mut self, transaction: TransactionId) {
        for reported in self.on.get(&transaction).cloned().unwrap_or_default() {
            if self
                .links
                .get(&reported)
                .is_some_and(|moves| moves.transactions.last() == Some(&transaction))
            {
                self.stays(&reported);
            }
        }
    }

    /// Notes that a batch ended `link`, on the transaction `on`, or made it when `live`. A link that is back where it was has not moved.
    fn moved(&mut self, reported: Reported, link: LinkId, on: TransactionId, live: bool) {
        let moves = self.links.entry(reported.clone()).or_default();
        if live && moves.transactions.first() == Some(&on) {
            self.links.remove(&reported);
            return;
        }
        if moves.transactions.last() != Some(&on) {
            moves.transactions.push(on);
        }
        moves.live = live.then_some(link);
        self.on.entry(on).or_default().push(reported);
    }
}

impl Journal<'_> {
    /// Reads what settling moved, for the undo of `target`, the exclusion of an import.
    ///
    /// The undo of an earlier exclusion, made while `target` stood, settled its purchases as if the import of `target` did not report them. So the reading starts at the earliest exclusion that stood until after `target` was made, or until after another one it found this way.
    pub(in crate::storage) fn settled_since(
        &self,
        target: BatchId,
    ) -> Result<Settled, StorageError> {
        let mut first = target.0;
        let mut statement = self.tx.prepare(
            "SELECT id, undone_by_batch_id FROM batches
             WHERE operation = 'exclude_import' AND id < ?1 AND undone_by_batch_id IS NOT NULL
             ORDER BY id DESC",
        )?;
        let mut rows = statement.query(params![target.0])?;
        while let Some(row) = rows.next()? {
            if row.get::<_, i64>(1)? > first {
                first = row.get(0)?;
            }
        }
        let mut settled = Settled::default();
        let mut statement = self.tx.prepare(ENTRIES)?;
        let mut rows = statement.query(params![first, target.0])?;
        while let Some(row) = rows.next()? {
            let by_bank: bool = row.get(0)?;
            let undone: bool = row.get(1)?;
            let field: Option<String> = row.get(3)?;
            let new: Option<String> = row.get(4)?;
            if let Some(on) = row.get::<_, Option<i64>>(6)?.map(TransactionId) {
                let reported = (ConnectionId(row.get(8)?), row.get(9)?, row.get(10)?);
                if by_bank {
                    settled.stays(&reported);
                    if field.is_none() {
                        settled.reported_anew(on);
                    }
                } else if undone || settled.links.contains_key(&reported) {
                    let link = LinkId(row.get(7)?);
                    settled.moved(reported, link, on, field.is_none());
                }
            } else if let Some(transaction) = row.get::<_, Option<i64>>(2)?.map(TransactionId) {
                if field.as_deref() != Some("category") {
                    settled.corrected(transaction);
                } else if undone {
                    match row.get::<_, Option<i64>>(5)?.map(TransactionId) {
                        Some(from) => {
                            let value = parse_category(new.as_deref())?;
                            let open = row.get::<_, bool>(11)? || !self.counted(from)?;
                            settled
                                .carried
                                .insert(transaction, Carried { from, value, open });
                        }
                        None => {
                            settled.carried.remove(&transaction);
                        }
                    }
                }
            }
        }
        Ok(settled)
    }

    /// Moves the link of each purchase that `import` reports, or an equal one, back to the transaction it was on before the exclusions `settled` starts at (ADR-0006 decision 17). A link stays when the bank changed its purchase since or reported it anew on the transaction the link is on, when only an exclusion that still stands moved it, when its feed reports that transaction again, or when another link of its feed was on that transaction too. Returns the transactions whose purchases have to be settled then.
    ///
    /// A link moves back as every link moves, by a new link, so the newest link of an identifier always joins the transaction that holds its purchase.
    pub(in crate::storage) fn move_links_back(
        &mut self,
        import: ImportId,
        settled: &mut Settled,
    ) -> Result<Vec<TransactionId>, StorageError> {
        let reached = self.reached_by(import)?;
        let copies = self.equal_to(&reached)?;
        settled.links.retain(|_, moves| {
            moves.live.is_some()
                && moves
                    .transactions
                    .last()
                    .is_some_and(|on| copies.contains(on))
        });
        let mut taken = Vec::new();
        let mut destinations = BTreeSet::new();
        for (reported, moves) in &settled.links {
            let (connection, account, _) = reported;
            if !destinations.insert((*connection, account, moves.transactions[0])) {
                taken.push(reported.clone());
                continue;
            }
            let held: Option<String> = self
                .tx
                .query_row(
                    "SELECT source_identifier FROM transaction_links
                     WHERE transaction_id = ?1 AND provider_connection_id = ?2 AND provider_account = ?3 AND removed_at IS NULL",
                    params![moves.transactions[0].0, connection.0, account],
                    |row| row.get(0),
                )
                .optional()?;
            if held.is_some_and(|held| {
                !settled
                    .links
                    .contains_key(&(*connection, account.clone(), held))
            }) {
                taken.push(reported.clone());
            }
        }
        for reported in taken {
            settled.stays(&reported);
        }
        // Every link ends before one is made, because a feed links a transaction, and an identifier a feed gives, only once at a time.
        for link in settled.links.values().filter_map(|moves| moves.live) {
            self.end(link)?;
        }
        for ((connection, account, identifier), moves) in &settled.links {
            let feed = Feed {
                connection: *connection,
                account,
            };
            self.link(feed, moves.transactions[0], identifier)?;
        }
        Ok(reached)
    }

    /// Every transaction with the account, the date and the amount of one of `transactions`, those included.
    fn equal_to(
        &self,
        transactions: &[TransactionId],
    ) -> Result<BTreeSet<TransactionId>, StorageError> {
        let identifiers =
            serde_json::Value::from_iter(transactions.iter().map(|transaction| transaction.0));
        let mut statement = self.tx.prepare(
            "SELECT id FROM transactions WHERE (account_id, posted_date, amount) IN (
                 SELECT account_id, posted_date, amount FROM transactions
                 WHERE id IN (SELECT value FROM json_each(?1))
             )",
        )?;
        let rows = statement.query_map(params![identifiers.to_string()], |row| {
            row.get(0).map(TransactionId)
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }
}
