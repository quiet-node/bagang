//! The reports that one batch linked or ended.

use super::Reported;
use std::collections::BTreeMap;

#[cfg(test)]
thread_local! {
    /// How many reports [`Reports`] gave on this thread.
    pub(in crate::storage::sync) static REPORTS_READ: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Each report whose link a batch made or ended, with its place before the batch. The map is private, so a test build counts every report that is read from it.
#[derive(Default)]
pub(super) struct Reports(BTreeMap<Reported, Option<i64>>);

impl Reports {
    /// Notes where the report was before the batch, unless the batch had it already.
    pub(super) fn note(&mut self, reported: Reported, before: Option<i64>) {
        self.0.entry(reported).or_insert(before);
    }

    /// The place of the report before the batch, when the batch linked or ended it.
    pub(super) fn get(&self, reported: &Reported) -> Option<&Option<i64>> {
        count();
        self.0.get(reported)
    }

    /// All reports in their order.
    pub(super) fn iter(&self) -> impl DoubleEndedIterator<Item = (&Reported, &Option<i64>)> {
        self.0.iter().inspect(|_| count())
    }
}

/// Counts one report read, in a test build only.
fn count() {
    #[cfg(test)]
    REPORTS_READ.set(REPORTS_READ.get() + 1);
}
