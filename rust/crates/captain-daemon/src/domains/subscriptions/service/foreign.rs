//! Pull requests that no task of Quoll made. The default watch of GitHub follows every open PR of
//! the person's login, and other tools open PRs under it too: five of those with red CI were five
//! cards in Needs you, about work Quoll had no part in (Luke, 12/25). They get no card, unless the
//! person asked for one with a watch of their own or by naming the PR in the source's config.

use captain_core::domains::wiki::ArtifactListParams;
use captain_core::{Ask, Core, Source, Watch};
use captain_protocol::CaptainError;
use serde_json::Value;

use super::{Observed, Subscriptions};
use crate::domains::subscriptions::pr_links::{prs_in, task_of_branch};

/// The watch a first start adds by itself (`sources/defaults.rs`): nobody asked for it.
fn is_default(sub: &Watch) -> bool {
    sub.task_id.is_none() && sub.created_by == "system"
}

/// Whether a task made the PR `key` on branch `head`, or has it as its own.
pub(super) fn of_a_task(c: &Core, key: &str, head: Option<&str>) -> Result<bool, CaptainError> {
    if let Some(head) = head
        && let Some(id) = task_of_branch(c, head)?
        // A branch can carry the id of another home's task.
        && c.task_get(&id).is_ok()
    {
        return Ok(true);
    }
    let prs = c.artifact_list(&ArtifactListParams {
        kind: Some("pr".into()),
        ..ArtifactListParams::default()
    })?;
    Ok(prs
        .iter()
        .flat_map(|a| prs_in(&a.ref_))
        .any(|(k, _)| k == key))
}

/// Whether the person named the PR in the source's config.
pub(super) fn named(source: &Source, key: &str) -> bool {
    let prs = source.config.get("prs").and_then(Value::as_array);
    prs.is_some_and(|prs| prs.iter().any(|p| p.as_str() == Some(key)))
}

impl Subscriptions {
    /// Whether `sub` keeps quiet about `o`: only the default watch does.
    pub(super) fn is_foreign(&self, sub: &Watch, o: &Observed) -> Result<bool, CaptainError> {
        if !is_default(sub) {
            return Ok(false);
        }
        let head = o.change.data.get("headRef").and_then(Value::as_str);
        self.store.query(|c| {
            Ok(!named(&c.source_get(&o.source_id)?, &o.item_key)
                && !of_a_task(c, &o.item_key, head)?)
        })
    }

    /// Whether the card `a` about the PR `key` came from the default watch, before it kept quiet
    /// about such PRs. A card does not say which watch made it: with one of the person's own that
    /// asks, it stays.
    pub(super) fn is_foreign_card(
        &self,
        a: &Ask,
        source: &Source,
        (key, head): (&str, Option<&str>),
    ) -> Result<bool, CaptainError> {
        if a.task_id.is_some() || a.author != format!("source:{}", source.id) {
            return Ok(false);
        }
        self.store.query(|c| {
            let theirs = c.watch_list(None)?.iter().any(|w| {
                w.task_id.is_none()
                    && !is_default(w)
                    && w.source_id.as_ref().is_none_or(|id| *id == source.id)
            });
            Ok(!theirs && !named(source, key) && !of_a_task(c, key, head)?)
        })
    }
}
