//! Approvals the person hears of elsewhere. Two approvals made three cards on which there was
//! nothing to do (real Claude, 12/25): the default watch of GitHub asks for each.

use std::collections::HashSet;

use captain_protocol::CaptainError;

use super::unheard::APPROVED;
use super::{Observed, Subscriptions};
use crate::domains::captain::is_listed;

/// A change of an item: its key and the observation's.
pub(super) type Of<'a> = (&'a str, &'a str);

pub(super) fn of(o: &Observed) -> Of<'_> {
    (&o.item_key, &o.change.observation_key)
}

impl Subscriptions {
    /// Those of `observed` that need no card of a watch without a task: of a PR in Quoll's list,
    /// which Quoll brings up to date, and the bare verdict next to the same approval with words. One
    /// that also asks for something in the code does not read "approved" and keeps its card.
    pub(super) fn known_approvals<'a>(
        &self,
        observed: &'a [Observed],
    ) -> Result<HashSet<Of<'a>>, CaptainError> {
        let approvals = || {
            let is = |o: &&Observed| o.change.summary.contains(APPROVED);
            observed.iter().filter(is)
        };
        let mut known = HashSet::new();
        for o in approvals() {
            let twice = o.change.kind == "pr.approved"
                && approvals().any(|w| w.item_key == o.item_key && w.change.kind == "pr.commented");
            if twice || self.store.query(|c| is_listed(c, &o.item_key))? {
                known.insert(of(o));
            }
        }
        Ok(known)
    }
}
