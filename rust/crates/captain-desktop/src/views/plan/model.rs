//! What the plan page shows, decided without GPUI so it is tested on Linux: the red approve bar,
//! and the comment column (the task table is `table/`). The GPUI view only lays these out.

use std::ops::Range;

use super::actions::{Action, approve, can_send_back};
use super::anchor::{spans, thread_range};
use super::data::{PlanData, Thread};
use super::mockup::Spot;
use super::table::rows::children;
use crate::views::asks::wording::plan_note;
use crate::{t, tf};

/// The bar across the top while the tree waits for the person (TUI review card, #138).
#[derive(Debug, Clone, PartialEq)]
pub struct Bar {
    pub ask_id: String,
    /// What is being approved, then what approve would refuse, and open comments.
    pub lines: Vec<String>,
    /// What the submitter wrote with it.
    pub note: Option<String>,
    /// The plan has moved since that was written.
    pub moved: Option<String>,
    pub approve: Action,
    /// "要求修改" goes to Captain only for a plan Captain submitted.
    pub can_send_back: bool,
}

/// Who submitted the plan, in the words the comment threads use (a leader reads 负责人 in both).
fn note_author(d: &PlanData, author: &str) -> String {
    if author == "captain" || author == "user" || author.starts_with("run:") {
        d.author(author)
    } else {
        t!("备注", "Note").to_owned()
    }
}

/// How many comments are open.
#[must_use]
pub fn open_line(d: &PlanData) -> Option<String> {
    match d.open_threads() {
        0 => None,
        1 => Some(t!("1 条评论没解决", "1 open comment").to_owned()),
        open => Some(tf!("{open} 条评论没解决", "{open} open comments")),
    }
}

/// `None` when no plan review is open on this tree.
#[must_use]
pub fn bar(d: &PlanData) -> Option<Bar> {
    let ask = d.review()?;
    let root = d.root()?;
    let s = d.summary();
    // Captain speaks of subtasks; counting the root too made the TUI card disagree with it.
    // Groups are not work of their own (12/24).
    let groups = d
        .live()
        .filter(|n| n.phase == "draft" && n.id != root.id && !children(d, &n.id).is_empty())
        .count();
    let kids = s
        .drafts
        .saturating_sub(groups + usize::from(root.phase == "draft"));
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
            "有 {} 个拆分方案没选：在任务表里右键方案选一个",
            "{} split options not picked: right-click an option in the task table to pick one",
            s.options
        ));
    } else if !s.missing.is_empty() {
        lines.push(tf!(
            "{} 个缺说明或完成条件：{}",
            "{} missing a brief or acceptance criteria: {}",
            s.missing.len(),
            s.missing.join(t!("、", ", "))
        ));
    }
    lines.extend(open_line(d));
    // plan.submit's note follows a "---" line in the ask body.
    let note = ask.body.split("\n---\n").nth(1).map_or("", str::trim);
    let (note, warnings) = plan_note(note);
    lines.extend(warnings.into_iter().map(str::to_owned));
    let note =
        (!note.is_empty()).then(|| tf!("{}：{note}", "{}: {note}", note_author(d, &ask.author)));
    // Captain often answers the comments by editing the tree without submitting again: the note
    // above then describes a plan that has since moved (dogfood #604). What changed before the
    // person wrote anything is the leader acting on the automatic check, which is part of the plan
    // they were shown; and a restart that brings the leader back touches the root (both 12/23).
    let changed = d.first_words_after(&ask.created_at).map_or(0, |at| {
        d.nodes
            .iter()
            .filter(|n| n.id != d.root_id && n.updated_at.as_str() > at)
            .count()
    });
    let moved = (changed > 0).then(|| {
        tf!(
            "计划交上来以后又改过（{changed} 个任务），上面的说明可能对不上了",
            "The plan changed after it was submitted (tasks changed: {changed}), so the note above may be out of date"
        )
    });
    Some(Bar {
        ask_id: ask.id.clone(),
        lines,
        note,
        moved,
        approve: approve(d, root),
        can_send_back: can_send_back(ask),
    })
}

/// A small task that ran straight away has no plan, only its own brief: the page says so, or it
/// reads as a plan someone forgot to write (Mac mini 12/22).
#[must_use]
pub fn no_plan(d: &PlanData) -> Option<&'static str> {
    let root = d.root()?;
    // A plan may be one task: approved, it still has its text (exploratory test 12/22).
    let written = d.doc.as_ref().is_some_and(|p| !p.prose().trim().is_empty());
    (root.phase != "draft" && d.nodes.len() == 1 && !written).then(|| {
        t!(
            "这个任务是直接跑的，没有另外做计划。下面是它的说明和完成条件。",
            "This task ran straight away, with no plan of its own. Below are its brief and acceptance criteria."
        )
    })
}

/// What a comment on this task as a whole is on, in words: the plan for the top-level task.
#[must_use]
pub fn about(d: &PlanData, task: &str) -> Option<String> {
    let node = d.node(task)?;
    Some(if can_comment(d) && task == d.root_id {
        t!("整份计划", "The whole plan").to_owned()
    } else {
        node.title.clone()
    })
}

/// A task that ran straight away has no plan to comment on.
#[must_use]
pub fn can_comment(d: &PlanData) -> bool {
    d.root().is_some() && no_plan(d).is_none()
}

/// One thread in the comment column.
#[allow(clippy::struct_excessive_bools)] // independent facts about the thread
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Card {
    pub id: String,
    /// The quoted words, or the task's title for a comment on a whole node.
    pub quote: String,
    /// `(author, body)` in order, authors in words (你, Captain, 计划检查…).
    pub comments: Vec<(String, String)>,
    pub resolved: bool,
    /// It ends with an answer the person has not read (`answers.rs`).
    pub new_answer: bool,
    /// Its text is gone from the plan: listed last, not highlighted.
    pub orphaned: bool,
    /// Not to sit under any words: they are gone, or it is settled and was never the person's (what
    /// the plan check and the leader sorted out stood between the tasks and the risks). Settled ones
    /// of the person's stay: the writer answers and settles in one go, and the answer went to the
    /// end of the page (Mac mini 12/23).
    pub loose: bool,
    /// Where it sits in PLAN.md now, to highlight and to scroll to.
    pub range: Option<Range<usize>>,
}

impl Card {
    /// Nothing in it is left for the person: short and grey.
    #[must_use]
    pub const fn settled(&self) -> bool {
        self.resolved && !self.new_answer
    }
}

/// Every thread, open ones first: settled ones above them hid what is left to do (12/22). Then in
/// the order the text appears in PLAN.md, orphans at the end (TUI: "找不到原文的评论").
#[must_use]
pub fn cards(d: &PlanData) -> Vec<Card> {
    let Some(doc) = &d.doc else {
        return Vec::new();
    };
    let all = spans(d, doc);
    let title = |t: &Thread| about(d, &t.task_id).unwrap_or_default();
    // A subtask's text lives in the task table now, not in the page's PLAN.md: its threads are
    // named by row instead of being called orphans.
    let numbers: Vec<(String, String)> = super::table::rows::rows(d)
        .into_iter()
        .map(|r| (r.id, r.number))
        .collect();
    let row_of = |t: &Thread| {
        numbers
            .iter()
            .find(|(id, _)| *id == t.task_id)
            .map(|(_, n)| n.clone())
    };
    let mut out: Vec<Card> = d
        .threads
        .iter()
        .map(|t| {
            let range = thread_range(&all, doc, t);
            let quote = if let Some(spot) = &t.spot {
                on_mockup(d, spot, &t.quote)
            } else if t.quote.is_empty() && d.node(&t.task_id).is_none() {
                // Merged or archived since: an empty pair of quotes said nothing (12/23).
                t!("已经不在计划里的任务", "a task no longer in the plan").to_owned()
            } else if t.quote.is_empty() {
                title(t)
            } else {
                as_read(&t.quote)
            };
            // The daemon marks a thread whose words are gone from the field itself.
            let row = (range.is_none() && t.spot.is_none() && t.state != "orphaned")
                .then(|| row_of(t))
                .flatten();
            // A comment on the mockup keeps its page, whatever the plan's text says now.
            let nowhere = range.is_none() && row.is_none() && t.spot.is_none();
            Card {
                id: t.id.clone(),
                quote: match &row {
                    Some(n) if t.quote.is_empty() => {
                        tf!("任务表 {n}「{}」", "Task table {n} “{}”", title(t))
                    }
                    Some(n) => tf!("任务表 {n} · {quote}", "Task table {n} · {quote}"),
                    None => quote,
                },
                comments: t
                    .comments
                    .iter()
                    .map(|c| (d.author(&c.author), c.body.clone()))
                    .collect(),
                resolved: t.resolved(),
                new_answer: false,
                orphaned: nowhere && !t.resolved(),
                loose: nowhere || t.resolved() && !t.comments.iter().any(|c| c.author == "user"),
                range,
            }
        })
        .collect();
    out.sort_by_key(|c| {
        (
            c.resolved,
            c.range.is_none(),
            c.range.as_ref().map_or(0, |r| r.start),
        )
    });
    out
}

/// Where on the mockup, in words: its page, and the text that was clicked.
#[must_use]
pub fn on_mockup(d: &PlanData, spot: &Spot, quote: &str) -> String {
    let page = super::mockup::title(d, &spot.page);
    let quote = quote.trim();
    if quote.is_empty() {
        tf!("Mockup · {page}", "Mockup · {page}")
    } else {
        tf!("Mockup · {page} · {quote}", "Mockup · {page} · {quote}")
    }
}

/// A quote as the page reads it: it is PLAN.md source, so `load` showed its backticks (#658).
pub(super) fn as_read(quote: &str) -> String {
    quote.replace("**", "").replace('`', "")
}

#[cfg(test)]
#[path = "model_tests.rs"]
mod tests;
