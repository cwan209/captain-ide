//! Where the clock went after the plan was approved: how many workers were at it at once, and what
//! was worked on again after its check. No agent sees either: each only knows its own subtask.

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;

use captain_core::VerdictResult;

use super::facts::{Cost, Fact, FactKind};
use super::gather::duration;
use super::shown::{Shown, long};
use crate::domains::text::clip;

/// With fewer subtasks there is little to do at once.
const TASKS_TO_SHARE_OUT: usize = 3;
const MOST_ALONE: usize = 5;
/// Shorter is the ordinary back and forth.
const LONG_MS: i64 = 120_000;

/// One run, on the clock.
#[derive(Debug, Clone)]
pub struct Span {
    pub task_id: String,
    pub title: String,
    pub from: i64,
    pub to: i64,
    /// What its verifier said, for the run of one.
    pub check: Option<VerdictResult>,
}

fn ms(ms: i64) -> u64 {
    u64::try_from(ms).unwrap_or(0)
}

/// The part of `spans` between `from` and `to`, where they overlap counted once.
fn covered(spans: &[&Span], from: i64, to: i64) -> i64 {
    let mut cut: Vec<_> = (spans.iter())
        .map(|s| (s.from.max(from), s.to.min(to)))
        .filter(|(a, b)| a < b)
        .collect();
    cut.sort_unstable();
    let (mut all, mut until) = (0, from);
    for (a, b) in cut {
        all += (b - a.max(until)).max(0);
        until = until.max(b);
    }
    all
}

/// How many worked at once in the tree `title`, from its approval to the end of its last worker.
#[must_use]
pub fn at_once(root_id: &str, title: &str, approved: i64, workers: &[Span]) -> Option<Fact> {
    let mut begun: HashMap<&str, i64> = HashMap::new();
    for w in workers {
        let first = begun.entry(&w.task_id).or_insert(w.from);
        *first = w.from.min(*first);
    }
    if begun.len() < TASKS_TO_SHARE_OUT {
        return None;
    }
    let end = workers.iter().map(|w| w.to).max()?;
    let mut edges: Vec<i64> = workers.iter().flat_map(|w| [w.from, w.to]).collect();
    edges.extend([approved, end]);
    edges.retain(|t| (approved..=end).contains(t));
    edges.sort_unstable();
    edges.dedup();

    let mut by_count = [0_i64; 4];
    // Title, how long, and how many had not begun when it was first alone.
    let mut alone: BTreeMap<&str, (&str, i64, usize)> = BTreeMap::new();
    let mut held = 0;
    for slice in edges.windows(2) {
        let &[from, to] = slice else { continue };
        let now: Vec<_> = (workers.iter())
            .filter(|w| w.from <= from && to <= w.to)
            .collect();
        by_count[now.len().min(3)] += to - from;
        // Alone at the very end, there was nothing left to do beside it.
        let left = begun.values().filter(|b| **b >= to).count();
        if now.len() < 2 && left > 0 {
            held += to - from;
            if let [one] = now[..] {
                alone.entry(&one.task_id).or_insert((&one.title, 0, left)).1 += to - from;
            }
        }
    }
    let [none, one, two, more] = by_count.map(|t| duration(ms(t)));
    let mut text = format!(
        "\"{}\": {} from the approval to the end of its last subtask. Workers at once: none for {none}, one for {one}, two for {two}, three or more for {more}. For {} at most one worked while other subtasks had not begun.",
        clip(title, 60),
        duration(ms(end - approved)),
        duration(ms(held)),
    );
    let mut alone: Vec<_> = alone
        .into_values()
        .filter(|(_, t, _)| *t >= LONG_MS)
        .collect();
    alone.sort_by_key(|(_, t, _)| -t);
    for (i, (title, t, left)) in alone.into_iter().take(MOST_ALONE).enumerate() {
        let start = if i == 0 { " Worked alone then:" } else { "," };
        let _ = write!(
            text,
            "{start} \"{}\" {} with {left} still to begin",
            clip(title, 40),
            duration(ms(t))
        );
    }
    let title = clip(title, 60);
    let ((all, all_en), (few, few_en)) = (long(ms(end - approved)), long(ms(held)));
    let shown = Shown::new(
        format!(
            "「{title}」批准后做了 {all}，其中 {few} 最多一个 agent 在做，而别的子任务还没开始"
        ),
        format!(
            "“{title}” took {all_en} after its approval; for {few_en} at most one agent worked while other subtasks had not begun"
        ),
    );
    Some(Fact {
        kind: FactKind::Pace,
        cost: Cost {
            calls: 0,
            ms: ms(held),
            usd: 0.0,
        },
        text,
        shown,
        task_id: Some(root_id.to_owned()),
    })
}

/// Work on a subtask between two of its checks.
#[must_use]
pub fn again(workers: &[Span], checks: &[Span]) -> Vec<Fact> {
    let mut by_task: BTreeMap<&str, Vec<&Span>> = BTreeMap::new();
    for c in checks {
        by_task.entry(&c.task_id).or_default().push(c);
    }
    let mut out = Vec::new();
    for (task_id, mut checks) in by_task {
        checks.sort_by_key(|c| c.from);
        let on_it: Vec<_> = workers.iter().filter(|w| w.task_id == task_id).collect();
        for pair in checks.windows(2) {
            let &[before, after] = pair else { continue };
            let worked = covered(&on_it, before.to, after.from);
            if worked < LONG_MS {
                continue;
            }
            let why = match before.check {
                Some(VerdictResult::Pass) => {
                    "after its check had PASSED (a merge or another change came later)"
                }
                Some(_) => "because its check did not pass",
                None => "after a check without a result",
            };
            let (zh, en) = long(ms(worked));
            let title = clip(&before.title, 60);
            let shown = if before.check == Some(VerdictResult::Pass) {
                Shown::new(
                    format!("「{title}」验收通过以后又做了 {zh}"),
                    format!("“{title}” was worked on for {en} more after its check had passed"),
                )
            } else {
                Shown::new(
                    format!("「{title}」验收没过，又做了 {zh}"),
                    format!("“{title}” was worked on for {en} more after a check"),
                )
            };
            out.push(Fact {
                kind: FactKind::Again,
                cost: Cost {
                    calls: 0,
                    ms: ms(worked),
                    usd: 0.0,
                },
                text: format!(
                    "\"{}\" was worked on for {} more {why}, then checked again",
                    clip(&before.title, 60),
                    duration(ms(worked)),
                ),
                shown,
                task_id: Some(task_id.to_owned()),
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIN: i64 = 60_000;

    fn span(task: &str, from: i64, to: i64, check: Option<VerdictResult>) -> Span {
        Span {
            task_id: task.to_owned(),
            title: task.to_uppercase(),
            from: from * MIN,
            to: to * MIN,
            check,
        }
    }

    #[test]
    fn it_counts_how_many_worked_at_once() {
        let workers = [
            span("a", 2, 12, None),
            span("b", 12, 20, None),
            span("c", 12, 16, None),
            span("d", 21, 30, None),
        ];
        let f = at_once("root", "Site", 0, &workers).unwrap();
        assert_eq!(
            f.text,
            "\"Site\": 30 min from the approval to the end of its last subtask. Workers at once: none for 3 min, one for 23 min, two for 4 min, three or more for 0 s. For 17 min at most one worked while other subtasks had not begun. Worked alone then: \"A\" 10 min with 3 still to begin, \"B\" 4 min with 1 still to begin"
        );
        assert_eq!(f.cost.ms, ms(17 * MIN));
        // Two subtasks have nothing to share out.
        assert_eq!(at_once("root", "Site", 0, &workers[..2]), None);
    }

    #[test]
    fn work_between_two_checks_was_done_again() {
        let workers = [
            span("a", 0, 10, None),
            span("a", 10, 23, None),
            span("b", 0, 30, None),
        ];
        let checks = [
            span("a", 9, 10, Some(VerdictResult::Pass)),
            span("a", 22, 23, Some(VerdictResult::Pass)),
            span("b", 10, 11, Some(VerdictResult::Partial)),
            span("b", 16, 17, Some(VerdictResult::Partial)),
            // Only what the verifier had not seen was missing.
            span("b", 18, 19, Some(VerdictResult::Pass)),
            // A group has checks and no worker of its own.
            span("group", 1, 2, Some(VerdictResult::Partial)),
            span("group", 20, 21, Some(VerdictResult::Pass)),
        ];
        let f = again(&workers, &checks);
        let texts: Vec<_> = f.iter().map(|f| f.text.as_str()).collect();
        assert_eq!(
            texts,
            [
                "\"A\" was worked on for 12 min more after its check had PASSED (a merge or another change came later), then checked again",
                "\"B\" was worked on for 5 min more because its check did not pass, then checked again",
            ]
        );
    }
}
