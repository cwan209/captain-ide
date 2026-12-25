//! The one sentence on a card: what goes on in the task now, or what it waits for. How far it is
//! says its ring, model and cost have a line of their own, and an earlier check's score is in its
//! details: beside the count of subtasks it read as a contradiction (Luke 12/25: "信息都混在一起").

use crate::store::model::{Data, Node};
use crate::views::sidebar::rollup::Rollup;
use crate::views::standing::standing;
use crate::views::status::Status;
use crate::{t, tf};

/// None once it is done: the tick says that. `under` are its subtasks, `status` the one its mark
/// shows.
#[must_use]
pub fn says(
    d: &Data,
    n: &Node,
    status: Status,
    under: &[&Node],
    rollup: &Rollup,
) -> Option<String> {
    let inside = match status {
        Status::NeedsYou if Status::of(d, n) != status => asking(d, n),
        Status::Running => at_work(d, under, rollup),
        _ => None,
    };
    inside.or_else(|| standing(d, n, status, rollup.doing(n, status), None))
}

/// `「学生名单」等你处理`: which of the tasks inside it waits for the person. The name first, since
/// the mark says the rest where a narrow card cuts it off.
fn asking(d: &Data, n: &Node) -> Option<String> {
    let mut on: Vec<&str> = Vec::new();
    for id in d.asks().filter_map(|a| a.task_id.as_deref()) {
        if id != n.id && !on.contains(&id) && d.is_under(id, &n.id) {
            on.push(id);
        }
    }
    let first = &d.node(on.first()?)?.title;
    Some(match on.len() - 1 {
        0 => tf!("「{first}」等你处理", "“{first}” needs you"),
        more => tf!(
            "「{first}」和另外 {more} 个等你处理",
            "“{first}” and {more} more need you"
        ),
    })
}

/// `正在做「日历排课」`: which of its subtasks work goes on in.
fn at_work(d: &Data, under: &[&Node], rollup: &Rollup) -> Option<String> {
    let on: Vec<_> = (under.iter())
        .map(|k| (*k, rollup.status(d, k)))
        .filter(|(_, s)| matches!(s, Status::Running | Status::Verifying))
        .collect();
    // What is still being made says more than what is being checked.
    let (first, status) = (on.iter())
        .find(|(_, s)| *s == Status::Running)
        .or_else(|| on.first())?;
    let verb = if *status == Status::Running {
        t!("正在做", "Doing ")
    } else {
        t!("正在验收", "Verifying ")
    };
    let first = &first.title;
    Some(match on.len() - 1 {
        0 => tf!("{verb}「{first}」", "{verb}“{first}”"),
        more => tf!(
            "{verb}「{first}」和另外 {more} 个",
            "{verb}“{first}” and {more} more"
        ),
    })
}
