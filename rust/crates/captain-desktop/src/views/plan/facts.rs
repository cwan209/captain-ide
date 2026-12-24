//! What changed in a plan, in a few plain lines for the bar. It listed every line that went and came,
//! in red and green, and four PRs becoming one was a word inside a sentence (Luke 12/24).

use super::changed::{Change, Kind, Read};
use super::data::{PlanData, PlanNode};
use super::marks::{Place, blocks, reworded, spots};
use super::parts::Decision;
use crate::{t, tf};

/// Decisions named; more are counted.
const NAMED: usize = 2;

/// How many PRs the plan opens: one, or one for each task right below the top.
fn prs(root: &str, nodes: &[PlanNode]) -> usize {
    let each = nodes
        .iter()
        .any(|n| n.id == root && n.pr_per_subtask == Some(true));
    let parts = nodes
        .iter()
        .filter(|n| n.parent_id.as_deref() == Some(root) && n.live() && !n.is_option);
    if each { parts.count().max(1) } else { 1 }
}

/// The text says something else in a place that no other line tells of. `decided`: one does of the
/// decisions.
fn other_text(read: &Read, now: &PlanData, changes: &[Change], decided: bool) -> bool {
    let spots = spots(&read.blocks, &blocks(now), changes);
    spots.iter().any(|s| match s.place {
        Place::Task(_) => false,
        Place::Decision(_) => !decided,
        _ => true,
    })
}

/// At most five lines, what matters most first.
#[must_use]
pub fn facts(read: &Read, now: &PlanData, changes: &[Change]) -> Vec<String> {
    if changes.is_empty() {
        return Vec::new();
    }
    let root = &now.root_id;
    let (was, is) = (prs(root, &read.nodes), prs(root, &now.nodes));
    // One in another place that says something else as well is both; the move is one of its lines.
    let also = |c: &&Change| c.kind == Kind::Moved && c.lines.len() > 1;
    let count = |kind| {
        let of = changes.iter().filter(|c| c.kind == kind).count();
        let both = changes.iter().filter(also).count();
        of + if kind == Kind::Edited { both } else { 0 }
    };
    let tasks = [
        (Kind::Added, t!("加了 {} 个", "{} added")),
        (Kind::Removed, t!("去掉 {} 个", "{} removed")),
        (Kind::Moved, t!("换了位置 {} 个", "{} moved")),
        (Kind::Edited, t!("改了 {} 个", "{} changed")),
    ];
    let tasks: Vec<String> = tasks
        .into_iter()
        .map(|(kind, words)| (count(kind), words))
        .filter(|(n, _)| *n > 0)
        .map(|(n, words)| words.replace("{}", &n.to_string()))
        .collect();
    let text = count(Kind::Text) > 0;
    let decided = if text { decisions(read, now) } else { None };
    let other = text && other_text(read, now, changes, decided.is_some());
    let only_text = text && tasks.is_empty() && decided.is_none() && was == is;
    [
        (was != is).then(|| tf!("PR：{was} 个 → {is} 个", "PRs: {was} → {is}")),
        (!tasks.is_empty()).then(|| tf!("任务：{}", "Tasks: {}", tasks.join(t!("，", ", ")))),
        decided,
        (count(Kind::Order) > 0).then(|| {
            t!(
                "先后顺序：有任务改了要等谁做完",
                "Order: some tasks wait for others than before"
            )
            .to_owned()
        }),
        (other && !only_text).then(|| {
            t!(
                "计划正文的文字也改了，改的地方有标记",
                "The plan's text changed too; the places are marked"
            )
            .to_owned()
        }),
        only_text.then(|| {
            t!(
                "只改了计划正文的文字，任务没变",
                "Only the plan's text changed, no task did"
            )
            .to_owned()
        }),
    ]
    .into_iter()
    .flatten()
    .collect()
}

fn decisions(read: &Read, now: &PlanData) -> Option<String> {
    let (old, new) = (&read.decisions, now.decisions());
    // One without a question has only its choice to be known by.
    let was = |q: &Option<String>| old.iter().find(|o| q.is_some() && o.question == *q);
    let turned: Vec<String> = new
        .iter()
        .filter(|d| was(&d.question).is_some_and(|o| o.choice != d.choice))
        .map(|d| {
            let q = d.question.as_deref().unwrap_or_default();
            let names = |d: &Decision| -> Vec<String> {
                d.sides().iter().map(|s| s.name.trim().to_owned()).collect()
            };
            let (old, new) = (was(&d.question).map(names).unwrap_or_default(), names(d));
            let old: Vec<&str> = old.iter().map(String::as_str).collect();
            let new: Vec<&str> = new.iter().map(String::as_str).collect();
            if reworded(&old, &new) {
                return tf!(
                    "{q} 的选项改写作「{}」",
                    "{q} the option now reads “{}”",
                    d.choice
                );
            }
            tf!("{q} 现在是「{}」", "{q} now “{}”", d.choice)
        })
        .collect();
    let new_ones = new
        .iter()
        .filter(|d| d.question.is_some() && was(&d.question).is_none())
        .count();
    let dropped = dropped(old, new);
    let more = turned.len().saturating_sub(NAMED);
    let mut said: Vec<String> = turned.into_iter().take(NAMED).collect();
    said.extend((more > 0).then(|| tf!("还改了 {more} 个", "{more} more changed")));
    said.extend((new_ones > 0).then(|| tf!("新加了 {new_ones} 个", "{new_ones} new")));
    said.extend(match dropped.as_slice() {
        [] => None,
        [q] => Some(tf!("去掉了「{q}」", "“{q}” is gone")),
        more => Some(tf!("去掉了 {} 个", "{} gone", more.len())),
    });
    (!said.is_empty()).then(|| tf!("决定：{}", "Decisions: {}", said.join(t!("；", "; "))))
}

/// The questions the plan no longer answers. No place on the page can carry a mark for them, and the
/// person approved without knowing (12/24). One asked in other words with the same choice is there.
fn dropped<'a>(old: &'a [Decision], new: &[Decision]) -> Vec<&'a str> {
    let known = |d: &Decision| old.iter().any(|o| o.question == d.question);
    let there = |o: &Decision| {
        new.iter()
            .any(|d| d.question == o.question || d.choice == o.choice && !known(d))
    };
    old.iter()
        .filter(|o| !there(o))
        .filter_map(|o| o.question.as_deref())
        .collect()
}

#[cfg(test)]
#[path = "facts_tests.rs"]
mod tests;
