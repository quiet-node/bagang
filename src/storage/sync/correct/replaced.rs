//! The categories that one batch took from transactions.

use super::Choice;
use crate::storage::rules::Setter;
use std::collections::BTreeMap;

#[cfg(test)]
thread_local! {
    /// How many categories [`Replaced`] gave or looked for on this thread.
    pub(in crate::storage::sync) static REPLACED_READ: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// What had set a category that a batch replaced, with the choice behind it.
type Old = (Setter, Choice);

/// Each category that a batch took from a transaction, by the choice behind the category that the transaction got instead, if it got one. The maps are private, so a test build counts every category that is read from them.
#[derive(Default)]
pub(super) struct Replaced {
    /// The first one that each choice replaced on any transaction.
    first: BTreeMap<Option<Choice>, Old>,
    /// The first one that each choice replaced on each transaction.
    on: BTreeMap<(i64, Option<Choice>), Old>,
}

impl Replaced {
    /// Notes that the batch replaced `old` by `new` on `transaction`.
    pub(super) fn note(&mut self, transaction: i64, new: Option<Choice>, old: Old) {
        self.first.entry(new).or_insert(old);
        self.on.entry((transaction, new)).or_insert(old);
    }

    /// The first category that `new` replaced on any transaction.
    pub(super) fn first(&self, new: Option<Choice>) -> Option<Old> {
        count();
        self.first.get(&new).copied()
    }

    /// The first category that `new` replaced on `transaction`.
    pub(super) fn on(&self, transaction: i64, new: Option<Choice>) -> Option<Old> {
        count();
        self.on.get(&(transaction, new)).copied()
    }
}

/// Counts one category read, in a test build only.
fn count() {
    #[cfg(test)]
    REPLACED_READ.set(REPLACED_READ.get() + 1);
}
