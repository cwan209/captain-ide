//! What a waiting leader is told about its tree.

use std::collections::HashSet;

use captain_adapters::Origin;
use captain_core::{Ask, AskKind, AskListParams, AskState, TaskIntent, TaskNode};
use captain_protocol::CaptainError;

use super::{Leaders, finished};
use crate::domains::text::utf16_prefix;

/// One line for a leader. Every message costs it a turn over its whole conversation: in 93 real
/// trees 4.5 % of the money went to leaders that woke up only to say there was nothing to do.
#[derive(Debug)]
pub(super) struct News {
    pub(super) line: String,
    /// Asks something of the leader, or may: it is told now. Other lines wait for one that does.
    pub(super) wakes: bool,
}

impl Leaders {
    pub(super) fn note(&self, root_id: &str, line: String) {
        self.keep(root_id, News { line, wakes: true });
    }

    /// Nothing is left for a worker to do, and what comes next starts without the leader.
    pub(super) fn work_is_over(&self, intent: TaskIntent) -> bool {
        finished(intent) || (intent == TaskIntent::Verify && self.verify.is_some())
    }

    pub(super) fn keep(&self, root_id: &str, news: News) {
        self.lock()
            .notes
            .entry(root_id.to_owned())
            .or_default()
            .push(news);
    }

    fn take_news(&self, root_id: &str) -> Option<Vec<News>> {
        let mut st = self.lock();
        if !st.notes.get(root_id)?.iter().any(|n| n.wakes) {
            return None;
        }
        st.notes.remove(root_id)
    }

    pub(super) async fn flush(&self, root: &TaskNode, leader_id: &str) {
        let Some(lines) = self.take_news(&root.task.id) else {
            return;
        };
        let snapshot = match self.snapshot(root, leader_id) {
            Ok(s) => s,
            Err(err) => {
                tracing::warn!(leader = leader_id, error = %err, "could not describe the tree");
                String::new()
            }
        };
        let text = format!(
            "[capi] News in your tree \"{}\":\n{}\n\n{snapshot}",
            root.task.title,
            lines
                .iter()
                .map(|n| format!("- {}", n.line))
                .collect::<Vec<_>>()
                .join("\n")
        );
        if let Err(err) = self
            .rt
            .run_control()
            .send_to_run(leader_id, &text, Origin::System)
            .await
        {
            tracing::warn!(leader = leader_id, error = %err, "could not tell the leader");
        }
    }

    /// Where the tree stands, sent with every piece of news so the leader need not look it up: on
    /// the Mac mini (12/16) a Haiku leader polled `task tree` and `ask list` until its context
    /// reached 224k tokens and it cost 95% of the run.
    fn snapshot(&self, root: &TaskNode, leader_id: &str) -> Result<String, CaptainError> {
        self.store.query(|c| {
            let nodes = c.task_nodes()?;
            let mut lines = Vec::new();
            let mut stack: Vec<(String, usize)> = vec![(root.task.id.clone(), 0)];
            let mut seen = HashSet::new();
            while let Some((id, depth)) = stack.pop() {
                if !seen.insert(id.clone()) {
                    continue;
                }
                let mut kids: Vec<&TaskNode> = nodes
                    .values()
                    .filter(|n| {
                        n.task.parent_id.as_deref() == Some(id.as_str())
                            && n.task.archived_at.is_none()
                    })
                    .collect();
                kids.sort_by(|a, b| a.task.ord.total_cmp(&b.task.ord));
                // Depth first in order: push in reverse, and emit each line when it is popped.
                for n in kids.into_iter().rev() {
                    stack.push((n.task.id.clone(), depth + 1));
                }
                if id != root.task.id
                    && let Some(n) = nodes.get(&id)
                {
                    lines.push(format!(
                        "{}- {} \"{}\": {}",
                        "  ".repeat(depth - 1),
                        n.task.id,
                        n.task.title,
                        n.task.intent.as_str()
                    ));
                }
            }
            let asks: Vec<String> = c
                .ask_list(&AskListParams {
                    state: Some(AskState::Open),
                    route_to: Some(format!("leader:{leader_id}")),
                    limit: Some(20),
                    ..AskListParams::default()
                })?
                .items
                .iter()
                .map(|a| {
                    format!(
                        "- {} ({}): {}",
                        a.id,
                        a.kind.as_str(),
                        utf16_prefix(a.body.split('\n').next().unwrap_or_default(), 160)
                    )
                })
                .collect();
            let mut out = vec![format!(
                "Tree now (version {} of {}):",
                root.task.version, root.task.id
            )];
            out.extend(lines);
            out.push(if asks.is_empty() {
                "No open asks for you.".to_owned()
            } else {
                format!("Open asks for you:\n{}", asks.join("\n"))
            });
            Ok(out.join("\n"))
        })
    }

    /// The open `verify_fail` ask on a tree's root that nothing has answered yet: no subtask
    /// changed since it was filed. Once one has (the leader added work and it got done), the tree
    /// is checked again.
    pub(super) fn unanswered_failure(
        &self,
        root_id: &str,
        below: &[TaskNode],
    ) -> Result<Option<Ask>, CaptainError> {
        let ask = self
            .store
            .query(|c| {
                c.ask_all(&AskListParams {
                    task_id: Some(root_id.to_owned()),
                    state: Some(AskState::Open),
                    ..AskListParams::default()
                })
            })?
            .into_iter()
            .find(|a| a.kind == AskKind::VerifyFail);
        Ok(ask.filter(|a| !below.iter().any(|n| n.task.updated_at > a.created_at)))
    }
}
