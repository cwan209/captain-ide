//! Captain opened a new top-level task for work that continued a tree it already had (Luke 12/23).
//! Its instructions say to look first; this makes it look: the first `task.create` of a top-level
//! task is refused with the trees in the same place, and the same command again goes through.
//! Only Captain: the person's own tasks go where they put them, leaders cannot make trees.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::sync::{Mutex, PoisonError};

use captain_core::{DisplayState, TaskCreateParams, TaskNode};
use captain_protocol::{CaptainError, ErrorCode, Role};

use super::Tasks;
use crate::clock::ms_from_iso;
use crate::domain::Call;
use crate::domains::captain::digest::{goal_line, recently_finished};
use crate::run_control::short_id;

/// Trees in one refusal, the last changed first.
const MAX_TREES: usize = 10;
/// Subtask titles per tree.
const MAX_KIDS: usize = 8;
/// A command repeated later than this is asked about again: other trees may be there by then.
const ASKED_MS: i64 = 30 * 60_000;

/// Titles of top-level tasks Captain was shown the trees for, and when.
#[derive(Debug, Default)]
pub(super) struct Asked(Mutex<HashMap<String, i64>>);

impl Asked {
    /// Whether this title was asked about just now. That uses it up: the next task of that name is
    /// new work again.
    fn take(&self, title: &str, now: i64) -> bool {
        let mut m = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        m.retain(|_, at| now - *at < ASKED_MS);
        m.remove(title).is_some()
    }

    fn put(&self, title: &str, now: i64) {
        let mut m = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        m.insert(title.to_owned(), now);
    }
}

/// Where a tree's work happens. `Unknown`: no repository settled yet, so it may be any of them.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Place {
    NoRepo,
    Repo(String),
    Unknown,
}

impl Place {
    fn may_be(&self, other: &Self) -> bool {
        self == other || *self == Self::Unknown || *other == Self::Unknown
    }
}

/// One tree as the refusal shows it.
fn row(n: &TaskNode, nodes: &HashMap<String, TaskNode>) -> String {
    let mut out = format!(
        "\n- {} \"{}\" ({})",
        short_id(&n.task.id),
        n.task.title,
        n.display_state
    );
    if let Some(goal) = goal_line(&n.task.brief) {
        let _ = write!(out, ": {goal}");
    }
    let mut kids: Vec<&TaskNode> = nodes
        .values()
        .filter(|k| {
            k.task.parent_id.as_deref() == Some(n.task.id.as_str()) && k.task.archived_at.is_none()
        })
        .collect();
    kids.sort_by(|a, b| a.task.ord.total_cmp(&b.task.ord));
    if !kids.is_empty() {
        let titles: Vec<&str> = kids
            .iter()
            .take(MAX_KIDS)
            .map(|k| k.task.title.as_str())
            .collect();
        let more = match kids.len().saturating_sub(MAX_KIDS) {
            0 => String::new(),
            m => format!(" and {m} more"),
        };
        let _ = write!(out, " Subtasks: {}{more}.", titles.join("; "));
    }
    out
}

fn refusal(title: &str, trees: &[&TaskNode], nodes: &HashMap<String, TaskNode>) -> CaptainError {
    let rows: String = trees
        .iter()
        .take(MAX_TREES)
        .map(|n| row(n, nodes))
        .collect();
    CaptainError::new(
        ErrorCode::Validation,
        format!(
            "not created yet: \"{title}\" would be a new tree. Does it belong to one of these, in the same place?{rows}"
        ),
    )
    .with_hint(
        "it belongs when it fixes, completes or continues what that tree is for: then add it there, the way your task-sizing skill says for that tree's state (a finished tree too). The same repository alone is no reason. If it is separate work, run the same command again: it goes through",
    )
}

impl Tasks {
    async fn place(&self, repo: Option<&str>, no_repo: bool) -> Place {
        if no_repo {
            return Place::NoRepo;
        }
        match self.worktrees.resolve_repo(repo).await {
            Ok(top) => Place::Repo(top),
            Err(_) => Place::Unknown,
        }
    }

    /// Refuses Captain's new top-level task once when there are trees it may belong to.
    pub(super) async fn ask_which_tree(
        &self,
        p: &TaskCreateParams,
        call: &Call,
    ) -> Result<(), CaptainError> {
        if call.caller.kind != Role::Captain || p.parent_id.is_some() || call.opts.dry_run {
            return Ok(());
        }
        let now = self.rt.clock.now_ms();
        if self.asked.take(&p.title, now) {
            return Ok(());
        }
        let nodes = self.store.query(captain_core::Core::task_nodes)?;
        let mut open: Vec<&TaskNode> = nodes
            .values()
            .filter(|n| n.task.parent_id.is_none())
            .filter(|n| match n.display_state {
                DisplayState::Cancelled | DisplayState::Archived => false,
                DisplayState::Done => recently_finished(n, now),
                _ => true,
            })
            .collect();
        open.sort_by_key(|n| std::cmp::Reverse(ms_from_iso(&n.task.updated_at)));
        let here = self.place(p.repo.as_deref(), p.no_repo == Some(true)).await;
        let mut trees = Vec::new();
        // One look per repository, however many trees it has.
        let mut seen: Vec<((Option<&str>, bool), Place)> = Vec::new();
        for n in open {
            let key = (n.task.repo.as_deref(), n.task.no_repo);
            let known = seen
                .iter()
                .find(|(k, _)| *k == key)
                .map(|(_, at)| at.clone());
            let there = if let Some(at) = known {
                at
            } else {
                let at = self.place(key.0, key.1).await;
                seen.push((key, at.clone()));
                at
            };
            if here.may_be(&there) {
                trees.push(n);
            }
        }
        if trees.is_empty() {
            return Ok(());
        }
        self.asked.put(&p.title, now);
        Err(refusal(&p.title, &trees, &nodes))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::testkit::{Harness, init_repo, set_intent};
    use captain_core::{RunRole, TaskIntent};

    async fn captain(h: &Harness, p: Value) -> Result<Value, captain_protocol::ErrorBody> {
        let c = h.agent(RunRole::Captain, None);
        h.call_as(&c, "task.create", p, crate::domain::CallOptions::default())
            .await
    }

    async fn tree(h: &Harness, p: Value) -> String {
        h.ok("task.create", p).await["task"]["id"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    #[tokio::test]
    async fn captain_is_shown_the_trees_once_then_may_go_on() {
        let h = Harness::new(true).await;
        // Nothing to compare with.
        captain(&h, json!({"title": "First"})).await.unwrap();
        let root = tree(
            &h,
            json!({"title": "Export notes", "brief": "Write CSV files."}),
        )
        .await;
        tree(&h, json!({"title": "Quote commas", "parentId": root})).await;
        let e = captain(&h, json!({"title": "Export header"}))
            .await
            .unwrap_err();
        for part in [
            "Export notes",
            "Write CSV files.",
            "Subtasks: Quote commas.",
        ] {
            assert!(e.message.contains(part), "{e:?}");
        }
        assert!(e.hint.unwrap().contains("run the same command again"));
        // Under a tree: no question.
        captain(&h, json!({"title": "Export header", "parentId": root}))
            .await
            .unwrap();
        // The same command again is Captain's answer, good for one task.
        captain(&h, json!({"title": "Export header"}))
            .await
            .unwrap();
        assert!(
            captain(&h, json!({"title": "Export header"}))
                .await
                .is_err()
        );
        // Nobody asks the person.
        tree(&h, json!({"title": "By hand"})).await;
    }

    #[tokio::test]
    async fn an_answer_does_not_last() {
        let h = Harness::new(true).await;
        tree(&h, json!({"title": "Export notes"})).await;
        assert!(captain(&h, json!({"title": "New"})).await.is_err());
        h.rt.clock.advance(ASKED_MS);
        assert!(captain(&h, json!({"title": "New"})).await.is_err());
    }

    #[tokio::test]
    async fn finished_trees_count_archived_cancelled_and_other_places_do_not() {
        let h = Harness::new(true).await;
        init_repo(&h.ws.join("other"));
        let done = tree(&h, json!({"title": "Shipped"})).await;
        set_intent(&h.store, &done, TaskIntent::Done);
        let gone = tree(&h, json!({"title": "Dropped"})).await;
        set_intent(&h.store, &gone, TaskIntent::Cancelled);
        let old = tree(&h, json!({"title": "Shelved"})).await;
        h.ok("task.archive", json!({"id": old})).await;
        tree(&h, json!({"title": "Elsewhere", "repo": "other"})).await;
        tree(&h, json!({"title": "Research", "noRepo": true})).await;
        let e = captain(&h, json!({"title": "Follow-up"}))
            .await
            .unwrap_err();
        assert!(e.message.contains("Shipped"), "{e:?}");
        for not in ["Dropped", "Shelved", "Elsewhere", "Research"] {
            assert!(!e.message.contains(not), "{e:?}");
        }
        let e = captain(&h, json!({"title": "More research", "noRepo": true}))
            .await
            .unwrap_err();
        assert!(e.message.contains("Research") && !e.message.contains("Shipped"));
    }
}
