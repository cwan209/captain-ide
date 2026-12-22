//! What the plan tab reads for its tree, as `Fetch` effects the frame sends, and how each answer
//! lands in [`PlanData`]. Answers are checked against the snapshot before they are trusted.

use captain_protocol::{Api, CaptainError, ErrorCode};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use super::plandata::{PlanData, PlanDoc, PlanNode, ReviewAsk, RunInfo, Thread};
use super::{Cx, Effect};

/// Tag, method and params of every read the plan tab needs for `root`.
#[must_use]
pub fn reads(root: &str) -> Vec<(&'static str, &'static str, Value)> {
    vec![
        (
            "plan:tree",
            "task.tree",
            json!({"rootId": root, "depth": 32}),
        ),
        // A tree with no plan row yet still has a PLAN.md: plan.get generates it from the tree.
        ("plan:doc", "plan.get", json!({"id": root})),
        ("plan:threads", "comment.list", json!({"rootId": root})),
        (
            "plan:asks",
            "ask.list",
            json!({"state": "open", "limit": 500}),
        ),
        ("plan:runs", "run.list", json!({"limit": 500})),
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
    Api::get()?.check_result(method, &v)?;
    serde_json::from_value(v)
        .map_err(|e| CaptainError::new(ErrorCode::Internal, format!("{method}: {e}")))
}

/// Put one answer in place. False when the tag is not one of [`reads`].
pub fn apply(d: &mut PlanData, tag: &str, v: Value) -> Result<bool, CaptainError> {
    #[derive(serde::Deserialize)]
    struct Tree {
        nodes: Vec<PlanNode>,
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
    match tag {
        "plan:tree" => d.nodes = parse::<Tree>("task.tree", v)?.nodes,
        "plan:doc" => d.doc = Some(parse::<PlanDoc>("plan.get", v)?),
        "plan:threads" => d.threads = parse::<Threads>("comment.list", plan_threads(v))?.threads,
        "plan:asks" => d.all_reviews = parse::<Asks>("ask.list", v)?.items,
        "plan:runs" => {
            d.runs = parse::<Runs>("run.list", v)?
                .items
                .into_iter()
                .map(|r| (r.id.clone(), r))
                .collect();
        }
        _ => return Ok(false),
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
    d.error = None;
    Ok(true)
}

/// One tree's [`PlanData`], read again whenever the daemon's state moves (the sum of the page's
/// event counts) or the page shows another tree. `prefix` keeps two feeds on one page apart.
#[derive(Debug, Default)]
pub struct Feed {
    pub data: PlanData,
    seen: Option<(String, u64, bool)>,
    prefix: &'static str,
}

impl Feed {
    #[must_use]
    pub fn new(prefix: &'static str) -> Self {
        Self {
            prefix,
            ..Self::default()
        }
    }

    pub fn changed(&mut self, cx: &Cx<'_>) -> Effect {
        // Before the page's store connects, reads fail: the first state that is loaded reads again.
        let now = (
            cx.root.to_owned(),
            cx.data.bumps.values().sum::<u64>(),
            cx.data.loaded && cx.data.connected,
        );
        if self.seen.as_ref() == Some(&now) {
            return Effect::None;
        }
        self.seen = Some(now);
        if self.data.root_id != cx.root {
            self.data = PlanData {
                root_id: cx.root.to_owned(),
                ..PlanData::default()
            };
        }
        Effect::Many(
            reads(cx.root)
                .into_iter()
                .map(|(tag, method, params)| Effect::Fetch {
                    tag: format!("{}{tag}", self.prefix),
                    method,
                    params,
                })
                .collect(),
        )
    }

    /// True when the answer was one of this feed's reads.
    pub fn reply(&mut self, tag: &str, result: Result<Value, CaptainError>) -> bool {
        let Some(tag) = tag.strip_prefix(self.prefix) else {
            return false;
        };
        match result.and_then(|v| apply(&mut self.data, tag, v)) {
            Ok(ours) => ours,
            Err(e) => {
                self.data.error = Some(e.body.message);
                // Read again at the next change instead of keeping a hole.
                self.seen = None;
                true
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_tags_are_left_to_others() {
        let mut d = PlanData::default();
        assert!(!apply(&mut d, "tree:detail", json!({})).unwrap());
        assert_eq!(reads("t_1").len(), 5);
    }
}
