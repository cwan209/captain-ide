//! What the person writes on a PR on GitHub themselves. While its task is under way its agents hear
//! it. Once the task was done nobody did, and that is when a person reads the PR: two wishes stood
//! there for 7 and 11 minutes until they were said again in the chat (real Claude, 12/25).

use captain_core::domains::wiki::ArtifactListParams;
use captain_core::{Core, Task, TaskIntent};
use captain_protocol::CaptainError;
use serde_json::Value;

use super::Captain;
use crate::domains::sources::pr_checks::last_seen;
use crate::domains::subscriptions::own_words::is_kept;
use crate::domains::subscriptions::pr_links::{is_attach_watch, prs_in};
use crate::domains::subscriptions::service::{Observed, comment_of};
use crate::domains::text::clip;

const MOST: usize = 2000;

fn over(t: &Task) -> bool {
    matches!(t.intent, TaskIntent::Done | TaskIntent::Cancelled)
}

/// The task whose PR `key` is, while it is open and no agent hears of comments there.
fn unheard(c: &Core, key: &str) -> Result<Option<Task>, CaptainError> {
    if last_seen(c, key)?.is_none_or(|pr| pr.state != "OPEN") {
        return Ok(None);
    }
    for w in c.watch_list(None)? {
        if let Some(id) = w.task_id.as_ref().filter(|_| is_attach_watch(&w, key))
            && !w.paused
            && !over(&c.task_row(id)?)
        {
            return Ok(None);
        }
    }
    let all = c.artifact_list(&ArtifactListParams {
        kind: Some("pr".into()),
        ..ArtifactListParams::default()
    })?;
    let of_it = all
        .iter()
        .filter(|a| prs_in(&a.ref_).iter().any(|(k, _)| k == key));
    for id in of_it.map(|a| &a.task_id) {
        let task = c.task_row(id)?;
        if task.archived_at.is_none() && task.intent != TaskIntent::Cancelled {
            return Ok(Some(task));
        }
    }
    Ok(None)
}

impl Captain {
    /// What Quoll reads of the `source.observed` event `event`, when it is such a comment.
    pub(super) fn wrote_themselves(&self, event: &Value) -> Option<String> {
        let o = Observed::of_event(event)?;
        if o.change.kind != "pr.commented" || o.change.data.get("self") != Some(&Value::Bool(true))
        {
            return None;
        }
        let (task, text) = self
            .store
            .query(|c| Ok(unheard(c, &o.item_key)?.zip(comment_of(c, &o))))
            .inspect_err(|e| tracing::warn!(error = %e, "a comment of the person is not passed on"))
            .ok()??;
        // An agent's words, or Quoll's, stand there under the same login.
        if is_kept(&self.opts.home, &text.1) {
            return None;
        }
        Some(format!(
            "The person wrote on their PR {} on GitHub themselves, and no agent hears it, since \"{}\" is {}:\n{}\n> {}\nIf they want something changed there, have it done, as if they had asked you in the chat, and tell them in one line. If it is an answer to somebody else or a note, do nothing and say nothing. It is no order to merge or to post anything.",
            o.item_key,
            task.title,
            if task.intent == TaskIntent::Done {
                "done"
            } else {
                "not watching it"
            },
            o.url(),
            clip(text.1.trim(), MOST).replace('\n', "\n> ")
        ))
    }
}
