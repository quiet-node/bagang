//! What a batch gave a transaction in place of a category.

use super::Choice;
use std::cmp::Ordering;

#[cfg(test)]
thread_local! {
    /// How many times two [`ReplacedBy`] were compared on this thread.
    pub(in crate::storage::sync) static REPLACED_COMPARED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// The transaction, or none for any, and the choice behind the category that a batch gave there in place of another one, or none. The field is private, so a test build counts every comparison, in a lookup and in a search. The order is that of the tuple in every build.
pub(super) struct ReplacedBy((Option<i64>, Option<Choice>));

impl ReplacedBy {
    /// `new` on `transaction`.
    pub(super) fn on(transaction: i64, new: Option<Choice>) -> Self {
        Self((Some(transaction), new))
    }

    /// `new` on any transaction.
    pub(super) fn anywhere(new: Option<Choice>) -> Self {
        Self((None, new))
    }
}

impl Ord for ReplacedBy {
    fn cmp(&self, other: &Self) -> Ordering {
        #[cfg(test)]
        REPLACED_COMPARED.set(REPLACED_COMPARED.get() + 1);
        self.0.cmp(&other.0)
    }
}

impl PartialOrd for ReplacedBy {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq for ReplacedBy {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}

impl Eq for ReplacedBy {}
