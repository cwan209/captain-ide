//! What a check of the work is told of its words that wait for the person. An agent did as the hook
//! told it, put an answer to a reviewer before the person and went on, and its finished task failed
//! three checks because the answer did not stand on GitHub (real Claude, 12/26).

use std::collections::HashSet;

use captain_core::{AskListParams, AskState, Core, TaskTreeParams};
use captain_protocol::CaptainError;

use super::{is_agreed, prs_of_tree, quoll_asks, read};
use crate::domains::sources::pr_status::pr_key_of;

const RULE: &str = "## Its words for GitHub\n\nAn agent never posts on GitHub by itself: what stands there stands under the person's name, so they see the words first, on a card, and Quoll posts them on a yes. That is all this work can do about it. So a step or criterion that such words are posted is met once they are before the person; that they do not stand on GitHub, or that the hook stopped the command, never lowers the result and is no step that did not run. Leave it out of the summary. The words of this work, as things stand:";

/// The part of a verifier's brief about words for GitHub of `task_id` and those under it; empty
/// without any.
pub fn told_to_a_check(c: &Core, task_id: &str) -> Result<String, CaptainError> {
    let tree = c.task_tree(&TaskTreeParams {
        root_id: Some(task_id.to_owned()),
        ..TaskTreeParams::default()
    })?;
    let ids: HashSet<String> = tree.nodes.into_iter().map(|n| n.task.id).collect();
    let mut lines = Vec::new();
    let urls = prs_of_tree(c, task_id)?.into_iter().map(|(_, url)| url);
    let prs: HashSet<String> = urls.collect();
    for ask in c.ask_all(&AskListParams::default())? {
        if ask.task_id.as_ref().is_some_and(|t| ids.contains(t))
            && let Some((url, _)) = read(&ask)
        {
            let state = match ask.state {
                AskState::Open => "waits for the person",
                _ if is_agreed(&ask) => "the person agreed, Quoll has posted it",
                _ => "the person did not want it posted",
            };
            lines.push(format!("- {url}: {state}"));
        } else if let Some(url) = prs.iter().find(|url| {
            let number = pr_key_of(url).and_then(|k| k.rsplit_once('#')?.1.parse().ok());
            number.is_some_and(|n| quoll_asks(&ask, url, n))
        }) {
            lines.push(format!("- {url}: waits for the person, on a card of Quoll"));
        }
    }
    if lines.is_empty() {
        return Ok(String::new());
    }
    Ok(format!("{RULE}\n{}", lines.join("\n")))
}
