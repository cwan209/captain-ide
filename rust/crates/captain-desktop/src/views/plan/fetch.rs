//! What the plan page reads for its tree and how each answer lands in [`PlanData`] (TUI
//! `planfetch.rs`). The page sends [`reads`] through the store whenever the daemon's state moves and
//! hands each answer to [`apply`]. Answers are checked against the snapshot before they are trusted.

use captain_protocol::{Api, CaptainError, ErrorCode};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use super::data::{Dep, PlanData, PlanDoc, PlanNode, ReviewAsk, RunInfo, Thread};
use crate::store::order;

/// One read: which part of [`PlanData`] it fills, and the call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    Tree,
    Doc,
    Threads,
    Asks,
    Answered,
    Runs,
    Status,
}

/// Part, method and params of every read the plan page needs for `root`.
#[must_use]
pub fn reads(root: &str) -> Vec<(Part, &'static str, Value)> {
    vec![
        (
            Part::Tree,
            "task.tree",
            json!({"rootId": root, "depth": 32}),
        ),
        // A tree with no plan row yet still has a PLAN.md: plan.get generates it from the tree.
        (Part::Doc, "plan.get", json!({"id": root})),
        (Part::Threads, "comment.list", json!({"rootId": root})),
        (
            Part::Asks,
            "ask.list",
            json!({"state": "open", "limit": 500}),
        ),
        (
            Part::Answered,
            "ask.list",
            json!({"state": "answered", "taskId": root, "limit": 100}),
        ),
        (Part::Runs, "run.list", json!({"limit": 500})),
        (Part::Status, "system.status", json!({})),
    ]
}

/// Threads on the diff (`field: code`) are the code tab's, not the plan's.
fn plan_threads(mut v: Value) -> Value {
    if let Some(all) = v.get_mut("threads").and_then(Value::as_array_mut) {
        all.retain(|t| t.get("field").and_then(Value::as_str) != Some("code"));
    }
    v
}

fn parse<T: DeserializeOwned>(method: &str, v: Value) -> Result<T, CaptainError> {
    Api::get()?.check_answer(method, &v)?;
    serde_json::from_value(v)
        .map_err(|e| CaptainError::new(ErrorCode::Internal, format!("{method}: {e}")))
}

/// As the sidebar and the tree list them: 1.3 stood before the 1.4 it waits for (12/24).
fn in_order(nodes: &mut Vec<PlanNode>, deps: &[Dep]) {
    let deps: Vec<_> = (deps.iter())
        .map(|x| (x.blocker_id.as_str(), x.blocked_id.as_str()))
        .collect();
    order::subtasks(nodes, &deps);
}

/// Put one answer in place. On a refusal `d.error` says why and the rest is kept, so the page reads
/// again at the next change instead of going blank.
pub fn apply(d: &mut PlanData, part: Part, result: Result<Value, CaptainError>) {
    match result.and_then(|v| fill(d, part, v)) {
        Ok(()) => d.error = None,
        Err(e) => d.error = Some(crate::views::problem::reason(&e)),
    }
}

fn fill(d: &mut PlanData, part: Part, v: Value) -> Result<(), CaptainError> {
    #[derive(serde::Deserialize)]
    struct Tree {
        nodes: Vec<PlanNode>,
        #[serde(default)]
        deps: Vec<Dep>,
    }
    #[derive(serde::Deserialize)]
    struct Threads {
        threads: Vec<Thread>,
    }
    #[derive(serde::Deserialize)]
    struct Asks {
        items: Vec<ReviewAsk>,
    }
    #[derive(serde::Deserialize)]
    struct Runs {
        items: Vec<RunInfo>,
    }
    #[derive(serde::Deserialize)]
    struct Status {
        #[serde(rename = "defaultModel")]
        default_model: Option<String>,
    }
    match part {
        Part::Status => d.default_model = parse::<Status>("system.status", v)?.default_model,
        Part::Tree => {
            let t = parse::<Tree>("task.tree", v)?;
            d.nodes = t.nodes;
            d.deps = t.deps;
            in_order(&mut d.nodes, &d.deps);
        }
        Part::Doc => {
            let mut doc = parse::<PlanDoc>("plan.get", v)?;
            super::table::rows::prose_only(&mut doc, &d.root_id);
            d.doc = Some(doc);
        }
        Part::Threads => {
            d.threads = parse::<Threads>("comment.list", plan_threads(v))?.threads;
            d.threads.retain(|t| !t.for_the_leader());
        }
        Part::Asks => d.all_reviews = parse::<Asks>("ask.list", v)?.items,
        Part::Answered => {
            d.answered = parse::<Asks>("ask.list", v)?.items;
            d.answered.retain(|a| a.kind == "plan_review");
        }
        Part::Runs => {
            d.runs = parse::<Runs>("run.list", v)?
                .items
                .into_iter()
                .map(|r| (r.id.clone(), r))
                .collect();
        }
    }
    d.reviews = d
        .all_reviews
        .iter()
        .filter(|a| {
            a.kind == "plan_review" && a.task_id.as_deref().is_some_and(|t| d.node(t).is_some())
        })
        .cloned()
        .collect();
    d.loaded = d.doc.is_some() && !d.nodes.is_empty();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refused_read_keeps_what_was_there() {
        let mut d = PlanData::default();
        assert_eq!(reads("t_1").len(), 7);
        apply(
            &mut d,
            Part::Doc,
            Ok(json!({"plan": null, "markdown": "# x\n", "sections": []})),
        );
        assert!(d.doc.is_some() && d.error.is_none());
        apply(
            &mut d,
            Part::Doc,
            Err(CaptainError::new(ErrorCode::Internal, "gone")),
        );
        assert_eq!(d.error.as_deref(), Some("Quoll 内部出错：gone"));
        assert!(d.doc.is_some());
        // Not the snapshot's shape: refused, not half-parsed.
        apply(&mut d, Part::Threads, Ok(json!({"nope": 1})));
        assert!(d.error.is_some());
    }

    /// Luke 12/24: "you need not show me these, let the leader handle them".
    #[test]
    fn what_the_plan_check_found_is_not_the_persons_to_read() {
        const RUN: &str = "run:r_00000000000000000000000000000001";
        let thread = |n: usize, label: Option<&str>, authors: &[&str]| {
            let id = format!("ct_{n:032x}");
            let at = "2026-12-24T01:00:00.000Z";
            let comment = |(i, who): (usize, &&str)| {
                json!({"id": format!("c_{n:016x}{i:016x}"), "threadId": id, "author": who,
                       "body": "x", "createdAt": at})
            };
            json!({
                "id": id, "taskId": "t_00000000000000000000000000000001",
                "rootId": "t_00000000000000000000000000000001", "field": "node", "quote": "",
                "prefix": "", "suffix": "", "state": "open", "label": label, "anchor": null,
                "createdAt": at, "updatedAt": at,
                "comments": authors.iter().enumerate().map(comment).collect::<Vec<_>>(),
            })
        };
        let mut d = PlanData::default();
        let all = [
            thread(1, None, &["user", RUN]),
            thread(2, Some("order"), &[RUN, "captain"]),
            thread(3, Some("reshape:granularity"), &[RUN]),
            // The person answered this one: it is their talk now.
            thread(4, Some("unclear"), &[RUN, "user"]),
        ];
        apply(&mut d, Part::Threads, Ok(json!({"threads": all})));
        assert_eq!(d.error, None);
        let left: Vec<&str> = d.threads.iter().map(|t| &t.id[t.id.len() - 1..]).collect();
        assert_eq!(left, ["1", "4"]);
    }

    #[test]
    fn a_task_stands_after_the_one_it_waits_for() {
        let node = |id: &str| PlanNode {
            id: id.into(),
            parent_id: (id != "t_0").then(|| "t_0".into()),
            ..PlanNode::default()
        };
        let mut nodes = ["t_0", "t_1", "t_2"].map(node).to_vec();
        in_order(
            &mut nodes,
            &[Dep {
                blocker_id: "t_2".into(),
                blocked_id: "t_1".into(),
            }],
        );
        let ids: Vec<&str> = nodes.iter().map(|n| n.id.as_str()).collect();
        assert_eq!(ids, ["t_0", "t_2", "t_1"]);
    }

    #[test]
    fn only_plan_reviews_on_this_tree_count() {
        let mut d = PlanData::default();
        let node = |id: &str| json!({"id": id, "parentId": null, "title": "x"});
        d.nodes = vec![serde_json::from_value(node("t_1")).unwrap_or_default()];
        d.all_reviews = vec![
            ReviewAsk {
                id: "a_1".into(),
                task_id: Some("t_1".into()),
                kind: "plan_review".into(),
                ..ReviewAsk::default()
            },
            ReviewAsk {
                id: "a_2".into(),
                task_id: Some("t_9".into()),
                kind: "plan_review".into(),
                ..ReviewAsk::default()
            },
        ];
        apply(
            &mut d,
            Part::Runs,
            Ok(json!({"items": [], "nextCursor": null})),
        );
        assert_eq!(d.error, None);
        assert_eq!(d.reviews.len(), 1);
        assert_eq!(d.review().map(|a| a.id.as_str()), Some("a_1"));
    }
}
