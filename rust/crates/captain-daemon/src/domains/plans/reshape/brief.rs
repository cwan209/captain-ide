//! What a reshape checker reads: the running tree with what each node has cost so far, why the
//! check runs now, and how to suggest a change. Shadow mode: it suggests, nothing is changed.

use std::collections::HashMap;

use captain_core::{TaskDep, TaskNode};

use crate::domains::plans::check::EarlierFinding;
use crate::domains::plans::check_text::{node_block, squash_ws};
use crate::run_control::short_id;

/// Why a reshape check runs, and what has happened on each node so far (task id → one line).
#[derive(Debug, Clone, Default)]
pub struct ReshapeInput {
    pub reasons: Vec<String>,
    pub signals: HashMap<String, String>,
}

const LOOK: &str = r"## What to suggest

Suggest a change only for subtasks that have not started (state todo, ready or blocked, worker
time 0). Running and done subtasks stay as they are: for a running one that is far over its
budget, you may say so (OVERRUN), but suggest no change to it.

Actions, each with the kind to report it under:
- DROP (granularity): finished work already did what this subtask asks. Check it in the code or
  in `git log -p` before you say so.
- SPLIT (granularity): this subtask is much bigger than its budget allows, judging by how far a
  similar finished sibling went over its own.
- MERGE (granularity): two subtasks that are each tiny, or that must change the same files.
  Name both.
- ORDER (order): two subtasks that will change the same files and could run at the same time;
  say which should wait for which, so their branches do not conflict.
- ADD (missing_work): finished work showed that something the top task needs is not in any
  subtask.
- REWRITE (unclear): a brief or acceptance that finished work made wrong or out of date.
- OVERRUN (granularity): a running subtask far over its budget; say what you see, change nothing.

Every acceptance line must survive a SPLIT or MERGE: say which new part each line goes to. A
tree that is going fine needs no change: then report nothing. At most five suggestions, the ones
that save the most work first.";

const REPORT: &str = r#"## How to report

For each suggestion, run once (the task id is the short id in the heading):
`capi plan finding <task id> --kind <granularity|missing_work|order|unclear> --body "<ACTION>: <the change> Because: <the numbers or code that show it> Saves: <the work or conflict it avoids>"`
When you are done, run exactly once, even if you suggest nothing:
`capi plan checked --summary "<one or two sentences: does the rest of this tree need to change?>"`"#;

impl ReshapeInput {
    /// The whole brief, with the tree inline so the checker needs no tool to read it.
    #[must_use]
    pub fn brief(
        &self,
        root_id: &str,
        nodes: &[TaskNode],
        deps: &[TaskDep],
        plain: bool,
        earlier: &[EarlierFinding],
        prose: &str,
    ) -> String {
        let title: HashMap<&str, &str> = nodes
            .iter()
            .map(|n| (n.task.id.as_str(), n.task.title.as_str()))
            .collect();
        let mut depth: HashMap<&str, usize> = HashMap::new();
        let blocks: Vec<String> = nodes
            .iter()
            .map(|n| {
                let d = if n.task.id == root_id {
                    0
                } else {
                    let p = n.task.parent_id.as_deref().unwrap_or(root_id);
                    depth.get(p).copied().unwrap_or(0) + 1
                };
                depth.insert(n.task.id.as_str(), d);
                let so_far = self
                    .signals
                    .get(&n.task.id)
                    .map_or("nothing recorded", String::as_str);
                format!(
                    "{}\n\nSo far: {so_far}",
                    node_block(n, d, nodes, deps, &title)
                )
            })
            .collect();
        let root_title = title
            .get(root_id)
            .map_or_else(|| short_id(root_id), |t| (*t).to_owned());
        let place = if plain {
            "This work has no repository; you start in its shared folder."
        } else {
            "You start in this task's checkout: finished subtasks' work is merged into its branch, so `git log -p` and the files show what they did. You cannot change anything here."
        };
        let parts = [
            format!("# Reshape check: {root_title}"),
            format!(
                "This tree was approved and is running: workers take its subtasks in dependency order, each knowing only its own brief and acceptance. Some have finished. Your job is to say whether the rest of the tree should change, given what has happened so far. You change nothing: your suggestions are recorded for the person to judge. {place}"
            ),
            format!(
                "## Why now\n\n{}",
                self.reasons
                    .iter()
                    .map(|r| format!("- {r}"))
                    .collect::<Vec<_>>()
                    .join("\n")
            ),
            if prose.trim().is_empty() {
                String::new()
            } else {
                format!("## The plan's prose\n\n{}", prose.trim())
            },
            format!(
                "## The tree\n\nThe first section is the top task; subtasks are nested by heading level. \"So far\" is what each one has cost; its budget is a rough guess from its size.\n\n{}",
                blocks.join("\n\n")
            ),
            LOOK.to_owned(),
            if earlier.is_empty() {
                String::new()
            } else {
                format!(
                    "## Already reported\n\nStill open from earlier checks; do not repeat them.\n\n{}",
                    earlier
                        .iter()
                        .map(|f| format!(
                            "- {} [{}] {}",
                            short_id(&f.task_id),
                            f.kind,
                            squash_ws(&f.body)
                        ))
                        .collect::<Vec<_>>()
                        .join("\n")
                )
            },
            REPORT.to_owned(),
        ];
        parts
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("\n\n")
    }
}
