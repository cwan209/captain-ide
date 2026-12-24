//! Short text about a task for its row in the sidebar (the only task tree beside its terminal,
//! Luke 12/21) and the title bar over its terminal.

use super::menu::is_live;
use crate::store::model::{Data, Dep, Node, usd};
use crate::views::status::{Status, done_of};
use crate::{t, tf};

/// The task `x` holds back still waits: neither end is over. A dependency stays after its first
/// task is done, and a task at work read as still waiting for it.
#[must_use]
pub fn still_waits(d: &Data, x: &Dep) -> bool {
    let over = |id: &str| {
        d.node(id)
            .is_some_and(|n| matches!(n.intent.as_str(), "done" | "cancelled"))
    };
    (x.until_merged == Some(true) || !over(&x.blocker_id)) && !over(&x.blocked_id)
}

/// The muted bits after a task's title in the sidebar: `⇠1` (waits on one task), `2/5` (of its
/// own subtasks done) and, `with_cost`, its cost; each only when there is something to say. The cost
/// shows only under the pointer: in a 240 px sidebar it left a subtask a few characters of title.
#[must_use]
pub fn meta(d: &Data, n: &Node, with_cost: bool) -> Vec<String> {
    let mut out = Vec::new();
    let waits = d
        .deps
        .iter()
        .filter(|x| x.blocked_id == n.id && still_waits(d, x))
        .count();
    if waits > 0 {
        out.push(format!("⇠{waits}"));
    }
    if let Some((done, total)) = done_of(d, n) {
        out.push(format!("{done}/{total}"));
    }
    if with_cost && n.badges.cost_usd > 0.0 {
        out.push(usd(n.badges.cost_usd, n.badges.cost_is_estimate));
    }
    out
}

/// The terminal's title bar: `任务名 · sonnet · 在跑 · 上下文 42%`. The run is the one the
/// terminal shows (the live one, else the one that did the work).
#[must_use]
pub fn terminal_title(d: &Data, n: &Node) -> String {
    let mut parts = vec![n.title.clone()];
    match d.run_of(n) {
        Some(r) => {
            parts.push(r.model.clone());
            parts.push(if is_live(r) {
                Status::of(d, n).label().to_owned()
            } else {
                t!("已结束", "ended").to_owned()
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
