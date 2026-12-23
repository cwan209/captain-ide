//! Which trees are drafts, whose they are and which card is about them.

use std::collections::{HashMap, HashSet};

use captain_core::domains::tasks::{HistoryParams, TaskTreeParams};
use captain_core::{
    Ask, AskKind, AskListParams, AskState, Core, RunRole, TaskIntent, TaskNode, TaskPhase,
};
use captain_protocol::CaptainError;

use super::{is_live_node, planner, top_of};

/// A draft tree waiting for the person's approval, with the latest change anywhere in it.
#[derive(Debug, Clone)]
pub(super) struct DraftTree {
    pub(super) root: TaskNode,
    pub(super) changed_at: String,
}

/// Top-level tasks of the trees with an open question to the person.
pub(super) fn asked_trees(c: &Core) -> Result<HashSet<String>, CaptainError> {
    let nodes = c.task_nodes()?;
    Ok(c.ask_list(&AskListParams {
        state: Some(AskState::Open),
        limit: Some(500),
        ..AskListParams::default()
    })?
    .items
    .into_iter()
    .filter(|a| a.kind == AskKind::Question && a.route_to == "user")
    .filter_map(|a| top_of(&nodes, nodes.get(a.task_id.as_ref()?)?))
    .collect())
}

/// Every plan review of a task, newest first.
pub(super) fn reviews_of(c: &Core, task_id: &str) -> Result<Vec<Ask>, CaptainError> {
    Ok(c.ask_list(&AskListParams {
        task_id: Some(task_id.to_owned()),
        limit: Some(200),
        ..AskListParams::default()
    })?
    .items
    .into_iter()
    .filter(|a| a.kind == AskKind::PlanReview)
    .collect())
}

/// Trees waiting for the user's plan approval: live top-level trees holding a live draft node (a
/// draft root, or Captain's draft split of an approved task), unless a live leader runs the tree:
/// drafts under it are the leader's to approve.
pub(super) fn draft_roots(c: &Core) -> Result<HashMap<String, DraftTree>, CaptainError> {
    let nodes = c.task_nodes()?;
    let led: HashSet<String> = c
        .runs_active()?
        .into_iter()
        .filter(|r| r.run.role == RunRole::Leader && r.run.state.is_live())
        .filter_map(|r| r.run.task_id)
        .collect();
    let mut out: HashMap<String, DraftTree> = HashMap::new();
    let mut changed: HashMap<String, String> = HashMap::new();
    for n in nodes.values() {
        let Some(top) = top_of(&nodes, n) else {
            continue;
        };
        let latest = changed.entry(top.clone()).or_default();
        if n.task.updated_at > *latest {
            latest.clone_from(&n.task.updated_at);
        }
        let Some(root) = nodes.get(&top) else {
            continue;
        };
        // A leader on an approved tree approves Captain's drafts under it; a leader on a draft
        // tree is writing its plan, which the person reviews like Captain's.
        let leads_run = led.contains(&root.task.id) && root.task.phase == TaskPhase::Approved;
        // Someone who set it to done wants no plan of it any more.
        let done = |n: &TaskNode| n.task.intent == TaskIntent::Done;
        if !is_live_node(root) || done(root) || leads_run || out.contains_key(&top) {
            continue;
        }
        if n.task.phase == TaskPhase::Draft && is_live_node(n) && !done(n) {
            out.insert(
                top,
                DraftTree {
                    root: root.clone(),
                    changed_at: String::new(),
                },
            );
        }
    }
    for (id, tree) in &mut out {
        tree.changed_at = changed
            .get(id)
            .cloned()
            .unwrap_or_else(|| tree.root.task.updated_at.clone());
    }
    Ok(out)
}

/// Every live draft node in the tree was created by the person (TUI or `capi` as the user), so
/// Captain has no part in it: nothing to send back to it (Mac mini 12/17).
pub(super) fn drafted_by_person(c: &Core, root_id: &str) -> Result<bool, CaptainError> {
    // A leader writing the plan of a tree the person created and kept whole leaves only the
    // person's own draft root: its plan is still the leader's, and its send-back must reach it
    // (Mac mini 12/21: the note went nowhere and the review had no 要求修改).
    if planner(c, root_id)?.is_some() {
        return Ok(false);
    }
    let tree = c.task_tree(&TaskTreeParams {
        root_id: Some(root_id.to_owned()),
        ..TaskTreeParams::default()
    })?;
    let drafts: Vec<&TaskNode> = tree
        .nodes
        .iter()
        .filter(|n| n.task.phase == TaskPhase::Draft && is_live_node(n))
        .collect();
    if drafts.is_empty() {
        return Ok(false);
    }
    for n in drafts {
        let history = c.task_history(&HistoryParams {
            id: n.task.id.clone(),
            limit: Some(500),
            cursor: None,
        })?;
        if !history
            .items
            .iter()
            .any(|i| i.kind == "task.created" && i.actor == "user")
        {
            return Ok(false);
        }
    }
    Ok(true)
}

/// A tree with subtasks whose top-level task has no prose yet.
pub(super) fn lacks_prose(c: &Core, root_id: &str) -> Result<bool, CaptainError> {
    let tree = c.task_tree(&TaskTreeParams {
        root_id: Some(root_id.to_owned()),
        ..TaskTreeParams::default()
    })?;
    if tree.nodes.iter().filter(|n| is_live_node(n)).count() < 2 {
        return Ok(false);
    }
    let prose = c
        .plan_get(root_id)?
        .plan
        .map(|p| p.prose)
        .unwrap_or_default();
    Ok(prose.trim().is_empty())
}
