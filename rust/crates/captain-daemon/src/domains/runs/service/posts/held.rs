//! What a check of the work is told of its words that wait for the person. An agent did as the hook
//! told it, put an answer to a reviewer before the person and went on, and its finished task failed
//! three checks because the answer did not stand on GitHub (real Claude, 12/26).

use std::collections::{BTreeSet, HashSet};

use captain_core::domains::tasks::LogParams;
use captain_core::{AskListParams, AskState, Core, TaskTreeParams};
use captain_protocol::CaptainError;

use super::super::Runs;
use super::{is_agreed, read};

const RULE: &str = "## Its words for GitHub\n\nAn agent never posts on GitHub by itself: what stands there stands under the person's name, so they see the words first, on a card, and Quoll posts them on a yes. That is all this work can do about it. So a step or criterion that such words are posted is met once they are before the person; that they do not stand on GitHub, or that the hook stopped the command, never lowers the result and is no step that did not run. Leave it out of the summary. The words of this work, as things stand:";

/// How the task's history says that Quoll's own card held an agent's words back.
const LEFT: &str = "note: An agent's words were not posted, Quoll asks the person itself: ";

impl Runs {
    /// The agent gets no card of its own then, and Quoll's names no task and may be answered before
    /// the check: finished work came back as partial for it (real Claude, 12/26).
    pub(super) fn left_to_quoll(&self, task: &str, url: &str) -> Result<(), CaptainError> {
        let line = format!("{LEFT}{url}");
        let past = self.store.query(|c| c.task_past(task))?;
        if past.iter().any(|i| i.text == line) {
            return Ok(());
        }
        let p = LogParams {
            id: task.to_owned(),
            kind: "note".into(),
            text: line.trim_start_matches("note: ").to_owned(),
        };
        self.store
            .command_as("system", |c, ctx| c.task_log(ctx, &p))?;
        Ok(())
    }
}

/// The part of a verifier's brief about words for GitHub of `task_id` and those under it; empty
/// without any.
pub fn told_to_a_check(c: &Core, task_id: &str) -> Result<String, CaptainError> {
    let tree = c.task_tree(&TaskTreeParams {
        root_id: Some(task_id.to_owned()),
        ..TaskTreeParams::default()
    })?;
    let ids: HashSet<String> = tree.nodes.into_iter().map(|n| n.task.id).collect();
    let mut lines = BTreeSet::new();
    for ask in c.ask_all(&AskListParams::default())? {
        if ask.task_id.as_ref().is_some_and(|t| ids.contains(t))
            && let Some((url, _)) = read(&ask)
        {
            let state = match ask.state {
                AskState::Open => "waits for the person",
                _ if is_agreed(&ask) => "the person agreed, Quoll has posted it",
                _ => "the person did not want it posted",
            };
            lines.insert(format!("- {url}: {state}"));
        }
    }
    for id in &ids {
        let past = c.task_past(id)?;
        let left = past.iter().filter_map(|i| i.text.strip_prefix(LEFT));
        lines.extend(left.map(|url| {
            format!("- {url}: left to Quoll, which asks the person itself about words there")
        }));
    }
    if lines.is_empty() {
        return Ok(String::new());
    }
    Ok(format!(
        "{RULE}\n{}",
        lines.into_iter().collect::<Vec<_>>().join("\n")
    ))
}
