//! `task.tree`: core's tree, with the long texts cut when the caller asks for it.

use captain_core::domains::tasks::{TaskTree, TaskTreeParams};
use captain_core::{TaskDep, TaskNode};
use serde::{Deserialize, Serialize};

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TreeParams {
    #[serde(flatten)]
    pub tree: TaskTreeParams,
    /// Most characters of each brief and acceptance. Opt-in, and marked: an app that did not know
    /// would save the short text over the whole one.
    pub max_text: Option<usize>,
}

#[derive(Debug, Serialize)]
pub struct Tree {
    nodes: Vec<Node>,
    deps: Vec<TaskDep>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Node {
    #[serde(flatten)]
    node: TaskNode,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    text_cut: bool,
}

/// Cuts `text` to its first `max` characters; whether anything went.
fn cut(text: &mut String, max: usize) -> bool {
    let Some((at, _)) = text.char_indices().nth(max) else {
        return false;
    };
    text.truncate(at);
    true
}

#[must_use]
pub fn shorten(tree: TaskTree, max: Option<usize>) -> Tree {
    let nodes = tree.nodes.into_iter().map(|mut node| {
        let text_cut = max.is_some_and(|max| {
            let brief = cut(&mut node.task.brief, max);
            cut(&mut node.task.acceptance, max) || brief
        });
        Node { node, text_cut }
    });
    Tree {
        nodes: nodes.collect(),
        deps: tree.deps,
    }
}
