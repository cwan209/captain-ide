//! What a task still waits for, and the title bar over its terminal.

use super::menu::is_live;
use crate::store::model::{Data, Dep, Node};
use crate::views::status::Status;
use crate::{t, tf};

/// The task `x` holds back still waits: neither end is over. A dependency stays after its first
/// task is done, or handed on what is needed of it, and a task at work read as still waiting for it.
#[must_use]
pub fn still_waits(d: &Data, x: &Dep) -> bool {
    let over = |id: &str| {
        d.node(id)
            .is_some_and(|n| matches!(n.intent.as_str(), "done" | "cancelled"))
    };
    let first_over =
        || x.handed_on == Some(true) || over(&x.blocker_id) || in_cancelled_part(d, &x.blocker_id);
    (x.until_merged == Some(true) || !first_over()) && !over(&x.blocked_id)
}

/// What is left undone in a cancelled part holds nothing back: nothing in it starts any more.
fn in_cancelled_part(d: &Data, id: &str) -> bool {
    let above = |id: &str| d.node(id)?.parent_id.clone();
    // Counted, so that a loop in what the daemon sent does not hang the window.
    std::iter::successors(above(id), |up| above(up))
        .take(64)
        .any(|up| d.node(&up).is_some_and(|n| n.intent == "cancelled"))
}

/// The terminal's title bar: `任务名 · sonnet · 在跑 · 上下文 42%`. The run is the one the
/// terminal shows (the live one, else the one that did the work).
#[must_use]
pub fn terminal_title(d: &Data, n: &Node) -> String {
    let mut parts = vec![n.title.clone()];
    match d.run_of(n) {
        Some(r) => {
            parts.push(r.model.clone());
            let status = Status::of(d, n);
            parts.push(match status {
                // Its agent is stopped on the way.
                Status::Archiving => status.label().to_owned(),
                _ if !is_live(r) => t!("已结束", "ended").to_owned(),
                // Over its own terminal the agent is there, it only rests.
                Status::Idle => t!("空闲", "Idle").to_owned(),
                _ => status.label().to_owned(),
            });
            // Taken over: the header says so, not only the detail's small text (#604).
            if r.taken_over && is_live(r) {
                parts.push(t!("你已接管", "you took over").to_owned());
            }
            if let Some(note) = is_live(r).then(|| super::talk::title_note(n, r)).flatten() {
                parts.push(note.to_owned());
            }
            if let Some(c) = r.ctx_pct {
                parts.push(tf!("上下文 {c:.0}%", "context {c:.0}%"));
            }
        }
        None => parts.push(t!("还没有运行", "not run yet").to_owned()),
    }
    // No cost here: the detail beside it says it (Luke 12/21, three costs on one page).
    parts.join(" · ")
}

#[cfg(test)]
mod tests;
