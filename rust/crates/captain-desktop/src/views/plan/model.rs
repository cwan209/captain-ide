//! What the plan page shows, decided without GPUI so it is tested on Linux: the red approve bar,
//! the comment column, and the plan tree rows. The GPUI view only lays these out.

use std::ops::Range;

use super::actions::{Action, approve, can_send_back};
use super::anchor::{spans, thread_range};
use super::data::{PlanData, Thread, plan_facts};
use crate::{t, tf};

/// The bar across the top while the tree waits for the person (TUI review card, #138).
#[derive(Debug, Clone, PartialEq)]
pub struct Bar {
    pub ask_id: String,
    /// What is being approved, then what approve would refuse, open comments, the submitter's note.
    pub lines: Vec<String>,
    pub approve: Action,
    /// "要求修改" goes to Captain only for a plan Captain submitted.
    pub can_send_back: bool,
}

fn note_author(author: &str) -> &'static str {
    match author {
        "captain" => "Captain",
        "user" => t!("你", "You"),
        a if a.starts_with("run:") => "agent",
        _ => t!("备注", "Note"),
    }
}

/// `None` when no plan review is open on this tree.
#[must_use]
pub fn bar(d: &PlanData) -> Option<Bar> {
    let ask = d.review()?;
    let root = d.root()?;
    let s = d.summary();
    // Captain speaks of subtasks; counting the root too made the TUI card disagree with it.
    let kids = s.drafts.saturating_sub(usize::from(root.phase == "draft"));
    let mut lines = vec![if kids > 0 {
        tf!(
            "计划等你批准 · {kids} 个子任务",
            "Plan awaits your approval · {kids} subtasks"
        )
    } else {
        t!(
            "计划等你批准 · 1 个任务",
            "Plan awaits your approval · 1 task"
        )
        .to_owned()
    }];
    if s.options > 0 {
        lines.push(tf!(
            "有 {} 个拆分方案没选：在计划树里右键方案选一个",
            "{} split options not picked: right-click an option in the plan tree to pick one",
            s.options
        ));
    } else if !s.missing.is_empty() {
        lines.push(tf!(
            "{} 个缺 brief 或完成条件：{}",
            "{} missing a brief or done-when: {}",
            s.missing.len(),
            s.missing.join(t!("、", ", "))
        ));
    }
    let open = d.open_threads();
    if open > 0 {
        lines.push(tf!("{open} 条评论没解决", "{open} comments open"));
    }
    // plan.submit's note follows a "---" line in the ask body.
    let note = ask.body.split("\n---\n").nth(1).map_or("", str::trim);
    if !note.is_empty() {
        lines.push(tf!("{}：{note}", "{}: {note}", note_author(&ask.author)));
    }
    // Captain often answers the comments by editing the tree without submitting again: the note
    // above then describes a plan that has since moved (dogfood #604).
    let changed = d
        .nodes
        .iter()
        .filter(|n| !ask.created_at.is_empty() && n.updated_at > ask.created_at)
        .count();
    if changed > 0 {
        lines.push(tf!(
            "提交审核后又改过 {changed} 个任务：上面的说明是提交时写的", "{changed} tasks changed after it was submitted for review: the notes above are from submission"
        ));
    }
    Some(Bar {
        ask_id: ask.id.clone(),
        lines,
        approve: approve(root),
        can_send_back: can_send_back(ask),
    })
}

/// One thread in the comment column.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Card {
    pub id: String,
    /// The quoted words, or the task's title for a comment on a whole node.
    pub quote: String,
    /// `(author, body)` in order, authors in words (你, Captain, 计划检查…).
    pub comments: Vec<(String, String)>,
    pub resolved: bool,
    /// Its text is gone from the plan: listed last, not highlighted.
    pub orphaned: bool,
    /// Where it sits in PLAN.md now, to highlight and to scroll to.
    pub range: Option<Range<usize>>,
}

/// Every thread, in the order its text appears in PLAN.md; open before resolved at the same spot,
/// orphans at the end (TUI: "找不到原文的评论").
#[must_use]
pub fn cards(d: &PlanData) -> Vec<Card> {
    let Some(doc) = &d.doc else {
        return Vec::new();
    };
    let all = spans(d, doc);
    let title = |t: &Thread| {
        d.node(&t.task_id)
            .map_or("", |n| n.title.as_str())
            .to_owned()
    };
    let mut out: Vec<Card> = d
        .threads
        .iter()
        .map(|t| {
            let range = thread_range(&all, doc, t);
            Card {
                id: t.id.clone(),
                quote: if t.quote.is_empty() {
                    title(t)
                } else {
                    as_read(&t.quote)
                },
                comments: t
                    .comments
                    .iter()
                    .map(|c| (d.author(&c.author), c.body.clone()))
                    .collect(),
                resolved: t.resolved(),
                orphaned: range.is_none() && !t.resolved(),
                range,
            }
        })
        .collect();
    out.sort_by_key(|c| {
        (
            c.range.is_none(),
            c.range.as_ref().map_or(0, |r| r.start),
            c.resolved,
        )
    });
    out
}

/// A quote as the page reads it: it is PLAN.md source, so `load` showed its backticks (#658).
fn as_read(quote: &str) -> String {
    quote.replace("**", "").replace('`', "")
}

/// One row of the plan tree beside the document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub id: String,
    pub title: String,
    pub depth: usize,
    /// `sonnet · high · 大小 M · 批次 2 · 关键`: plan-time facts only, never run state (#162).
    pub facts: String,
    pub open_comments: usize,
    pub draft: bool,
    pub option: bool,
    /// Set on the first row of each batch among siblings: "批次 2".
    pub batch: Option<String>,
}

#[must_use]
pub fn rows(d: &PlanData) -> Vec<Row> {
    let mut last_batch: Vec<Option<u32>> = Vec::new();
    d.ordered()
        .into_iter()
        .map(|n| {
            let depth = d.depth(&n.id);
            last_batch.truncate(depth + 1);
            last_batch.resize(depth + 1, None);
            let batch = match (n.wave, &n.parent_id) {
                (Some(w), Some(_)) if last_batch[depth] != Some(w) => {
                    last_batch[depth] = Some(w);
                    Some(tf!("批次 {}", "batch {}", w + 1))
                }
                _ => None,
            };
            Row {
                id: n.id.clone(),
                title: n.title.clone(),
                depth,
                facts: plan_facts(n, &d.inherited(&n.id), d.default_model.as_deref()),
                open_comments: d.open_on(&n.id),
                draft: n.phase == "draft",
                option: n.is_option,
                batch,
            }
        })
        .collect()
}

#[cfg(test)]
#[path = "model_tests.rs"]
mod tests;
