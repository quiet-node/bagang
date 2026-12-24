use super::{Reported, Settled};
use crate::storage::sync::{ConnectionId, LinkId, TransactionId};

/// Each of five links of one feed moved to the copy the next one left. When the bank changes the purchase of the last to move, that link stays, so the copy the one before it would go back to is taken, and so on: none of them can go back.
#[test]
fn a_link_that_stays_keeps_every_link_that_would_need_its_copy() {
    let reported =
        |copy: i64| -> Reported { (ConnectionId(1), "acct-1".to_owned(), format!("p-{copy}")) };
    let mut settled = Settled::default();
    for copy in 1..=5 {
        let link = LinkId(copy);
        settled.moved(reported(copy), link, TransactionId(copy + 1), false);
        settled.moved(reported(copy), LinkId(copy + 5), TransactionId(copy), true);
    }
    assert_eq!(settled.links.len(), 5);

    settled.stays(&reported(5));

    assert!(settled.links.is_empty(), "{:?}", settled.links.keys());
}
