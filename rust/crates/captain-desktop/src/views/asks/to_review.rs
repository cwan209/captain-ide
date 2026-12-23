//! Which finished PRs only wait for the person to read and merge them. They get no card: one per PR
//! would be noise. The tray says it in a line ([`super::review_line`]), because "nothing needs you"
//! was wrong while they waited (real Claude, 12/23).

use std::collections::BTreeSet;

use serde_json::Value;

use crate::store::model::Data;
use crate::views::task::prs::{Pr, Prs};

/// The main tasks with a PR, from `artifact.list`; what is archived waits for nobody.
#[must_use]
pub fn trees(d: &Data, artifacts: &Value) -> Vec<String> {
    let items = artifacts.get("items").and_then(Value::as_array);
    let trees: BTreeSet<&str> = items
        .into_iter()
        .flatten()
        .filter_map(|a| a.get("taskId")?.as_str())
        .map(|t| d.root_of(t))
        .filter(|t| d.node(t).is_some_and(|n| n.archived_at.is_none()))
        .collect();
    trees.into_iter().map(str::to_owned).collect()
}

/// Those of `task.prs` as the daemon gave it, not through [`crate::views::task::prs::read`], which
/// also says "you" for a PR without a card.
#[must_use]
pub fn open_ones(result: &Value) -> Vec<Pr> {
    let prs: Prs = serde_json::from_value(result.clone()).unwrap_or_default();
    prs.items.into_iter().filter(only_waits).collect()
}

/// Open and green, nobody is at it, and no card asks about it.
fn only_waits(p: &Pr) -> bool {
    // "nobody" has a problem to mend; "you" has its card.
    matches!(p.doing.state.as_str(), "none" | "watching")
        && p.status.as_ref().is_some_and(|s| {
            s.state == "OPEN" && matches!(s.checks.as_deref(), None | Some("SUCCESS"))
        })
}

/// Of `prs`, those whose task is done now: before that, more commits come.
#[must_use]
pub fn ready<'a>(d: &Data, prs: &'a [Pr]) -> Vec<&'a Pr> {
    let done = |p: &&Pr| {
        d.node(&p.task_id)
            .is_some_and(|n| n.display_state == "done")
    };
    prs.iter().filter(done).collect()
}

/// What to call it in a list.
#[must_use]
pub fn name(p: &Pr) -> String {
    let named = p.title.clone().or_else(|| p.key.clone());
    named.unwrap_or_else(|| p.url.clone())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::store::model::Node;

    fn node(id: &str, parent: Option<&str>, state: &str) -> Node {
        Node {
            id: id.into(),
            parent_id: parent.map(str::to_owned),
            display_state: state.into(),
            ..Node::default()
        }
    }

    #[test]
    fn a_green_pr_of_a_finished_task_waits() {
        let pr = |url: &str, task: &str, doing: &str, state: &str, checks: Option<&str>| {
            json!({"taskId": task, "url": url, "doing": {"state": doing},
                "status": {"state": state, "draft": true, "checks": checks, "mergeable": "MERGEABLE"}})
        };
        let prs = open_ones(&json!({"items": [
            pr("ready", "t_b", "watching", "OPEN", Some("SUCCESS")),
            pr("no-ci", "t_b", "none", "OPEN", None),
            pr("ci-runs", "t_b", "watching", "OPEN", Some("PENDING")),
            pr("conflict", "t_b", "nobody", "OPEN", Some("SUCCESS")),
            pr("has-a-card", "t_b", "you", "OPEN", Some("SUCCESS")),
            pr("merged", "t_b", "none", "MERGED", Some("SUCCESS")),
            pr("task-at-work", "t_a", "none", "OPEN", None),
        ]}));
        let d = Data {
            nodes: vec![
                node("t_a", None, "running"),
                node("t_b", Some("t_a"), "done"),
            ],
            ..Data::default()
        };
        let urls: Vec<&str> = ready(&d, &prs).iter().map(|p| p.url.as_str()).collect();
        assert_eq!(urls, ["ready", "no-ci"]);
    }

    #[test]
    fn each_tree_is_read_once() {
        let mut d = Data {
            nodes: vec![node("t_a", None, "done"), node("t_b", Some("t_a"), "done")],
            ..Data::default()
        };
        let all = json!({"items": [{"taskId": "t_a"}, {"taskId": "t_b"}, {"taskId": "t_gone"}]});
        assert_eq!(trees(&d, &all), ["t_a"]);
        d.nodes[0].archived_at = Some("2026-12-23T00:00:00Z".into());
        assert!(trees(&d, &all).is_empty());
    }
}
