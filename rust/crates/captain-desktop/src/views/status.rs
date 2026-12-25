//! A task's state as every page shows it (sidebar, tree diagram, task page): one label per state,
//! a shape for how it moves, and a tone. On the desktop only a failure may be red, only "needs you" amber,
//! only "done" green and only work going on light blue (`ui::tone`), and no two of those share a shape, so none relies on colour.

use crate::store::model::{Data, Node, Run};
use crate::t;
use crate::ui::tone::Tone;
use crate::views::task::rows::still_waits;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    NeedsYou,
    Running,
    Idle,
    Verifying,
    PlanCheck,
    /// A draft whose plan is being written right now.
    Planning,
    Failed,
    Blocked,
    /// Set to `blocked` (暂停): the tree is paused until someone sets it back to todo (#663).
    Paused,
    Draft,
    Todo,
    Done,
    Cancelled,
    Option,
    Archived,
    /// The person archived it here and the daemon is not done yet (`Store::archiving`).
    Archiving,
}

impl Status {
    /// The order is the TUI's `icon_of`: an open ask wins, then a plan option, then a live
    /// plan check or verifier, then an idle leaf, then the daemon's display state.
    #[must_use]
    pub fn of(d: &Data, n: &Node) -> Self {
        if d.is_archiving(&n.id) {
            return Self::Archiving;
        }
        Self::kept(d, n)
    }

    /// What it was before the person archived it, and is again if that fails.
    #[must_use]
    pub fn kept(d: &Data, n: &Node) -> Self {
        if d.asks()
            .any(|a| a.task_id.as_deref() == Some(n.id.as_str()))
        {
            return Self::NeedsYou;
        }
        Self::work(d, n)
    }

    /// Where the work itself is, whatever waits on the person beside it.
    #[must_use]
    pub fn work(d: &Data, n: &Node) -> Self {
        match Self::now(d, n) {
            Self::Idle | Self::Todo if d.between.contains(&n.id) => Self::Running,
            status => status,
        }
    }

    /// The same at this very moment, also between two steps (`views::between`).
    #[must_use]
    pub(super) fn now(d: &Data, n: &Node) -> Self {
        if n.is_option && n.archived_at.is_none() {
            return Self::Option;
        }
        let checking = |plan: bool| {
            d.runs.values().any(|r| {
                r.task_id.as_deref() == Some(n.id.as_str())
                    && r.role == "verifier"
                    && (r.purpose.as_deref() == Some("plan_check")) == plan
                    && live(r)
            })
        };
        // A plan check reads a split, not finished work: the TUI's detail keeps them apart.
        if checking(true) {
            return Self::PlanCheck;
        }
        // A failed check that the person has run again leaves the task to do meanwhile.
        if checking(false) || n.intent == "todo" && d.checking.contains_key(&n.id) {
            return Self::Verifying;
        }
        match n.display_state.as_str() {
            // A parent's leader idles while its children work, so a parent counts as idle only once
            // nothing below it works either (it read "Running" for hours, Mac mini 12/22).
            "running" if d.run_of(n).is_some_and(idle) && !busy_below(d, n) => {
                // Handed over: the repository's check commands run first, with no agent at work.
                // It read "Not running" for as long as `make test` took (12/24).
                if n.intent == "verify" {
                    Self::Verifying
                } else {
                    Self::Idle
                }
            }
            "running" => Self::Running,
            // The daemon calls every draft one, also when the person dropped it or did it by hand.
            "draft" if n.intent == "cancelled" => Self::Cancelled,
            "draft" if n.intent == "done" => Self::Done,
            "draft" if d.run_of(n).is_some_and(|r| live(r) && r.at_work()) => Self::Planning,
            "draft" => Self::Draft,
            "failed" => Self::Failed,
            // display_state "blocked" also covers a task that only waits on a blocker or a paused
            // parent: the person could not tell their pause from a wait (#670).
            "blocked" if n.intent == "blocked" => Self::Paused,
            "blocked" => Self::Blocked,
            "verify" => Self::Verifying,
            "done" => Self::Done,
            "cancelled" => Self::Cancelled,
            "archived" => Self::Archived,
            // Its leader was stopped; the scheduler still runs the subtasks.
            _ if n.child_count > 0 && working_below(d, n) => Self::Running,
            // The daemon says "todo" for these too: "Not started" named no reason.
            _ if held(d, n) => Self::Blocked,
            // Stopped, sent back or taken up again: "not started" denied the work that is there.
            _ if worked_on(d, n) => Self::Idle,
            _ => Self::Todo,
        }
    }

    /// Not begun, or held up by something else: nothing to look at yet, so its name is quiet.
    #[must_use]
    pub fn is_later(self) -> bool {
        matches!(self, Self::Blocked | Self::Draft | Self::Todo)
    }

    #[must_use]
    pub fn tone(self) -> Tone {
        match self {
            Self::NeedsYou => Tone::Waiting,
            Self::Done => Tone::Success,
            Self::Failed => Tone::Failed,
            Self::Running | Self::Verifying | Self::PlanCheck | Self::Planning => Tone::Running,
            _ => Tone::Text,
        }
    }

    /// The mark as a letter, for running text. As few as the marks: a shape of its own for every
    /// state said nothing to the person (Luke 12/23), the words beside it do.
    #[must_use]
    pub fn shape(self) -> &'static str {
        match self {
            Self::NeedsYou => "?",
            Self::Running | Self::Verifying | Self::PlanCheck | Self::Planning => "●",
            Self::Idle | Self::Blocked | Self::Draft | Self::Todo => "○",
            Self::Failed => "✕",
            Self::Paused => "‖",
            Self::Done => "✓",
            Self::Cancelled => "⊘",
            Self::Option => "◇",
            Self::Archived | Self::Archiving => "▣",
        }
    }

    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::NeedsYou => t!("等你处理", "Needs you"),
            Self::Running => t!("进行中", "Working"),
            // A worker idles once its turn ends, which mostly waits on the tree, not on the
            // person (only an ask does): "等输入" read as "type something".
            Self::Idle => t!("没人在做", "Not running"),
            Self::Verifying => t!("验收中", "Verifying"),
            Self::PlanCheck => t!("检查计划", "Checking plan"),
            Self::Planning => t!("写计划", "Planning"),
            Self::Failed => t!("失败", "Failed"),
            Self::Blocked => t!("等待中", "Waiting"),
            Self::Paused => t!("已暂停", "Paused"),
            Self::Draft => t!("草稿", "Draft"),
            Self::Todo => t!("还没开始", "Not started"),
            Self::Done => t!("完成", "Done"),
            Self::Cancelled => t!("已取消", "Cancelled"),
            Self::Option => t!("备选方案", "Option"),
            Self::Archived => t!("已归档", "Archived"),
            Self::Archiving => t!("归档中", "Archiving"),
        }
    }
}

/// A message from Claude's queue starts a turn with the run still `idle`.
fn idle(r: &Run) -> bool {
    r.state == "idle" && !r.reports_working()
}

/// Whether the task, or one above it, waits for another, or one above it is paused.
fn held(d: &Data, n: &Node) -> bool {
    let waits = |id: &str| (d.deps.iter()).any(|x| x.blocked_id == id && still_waits(d, x));
    if waits(&n.id) {
        return true;
    }
    let (mut up, mut left) = (n.parent_id.as_deref(), d.nodes.len());
    while let Some(p) = up.and_then(|id| d.node(id)).filter(|_| left > 0) {
        if p.intent == "blocked" || waits(&p.id) {
            return true;
        }
        up = p.parent_id.as_deref();
        left -= 1;
    }
    false
}

/// Whether an agent was at the task itself before; an eval's versions are not its work.
fn worked_on(d: &Data, n: &Node) -> bool {
    d.runs.values().any(|r| {
        r.task_id.as_deref() == Some(n.id.as_str())
            && r.role != "verifier"
            && !only_planned(n, r)
            && r.variant.is_none()
            && !live(r)
    })
}

/// Whether `r` wrote the plan of a task without parts, which another agent carries out. Just approved
/// and waiting for a free place, it read "Not running" for up to 50 seconds (real Claude, 12/25).
pub(super) fn only_planned(n: &Node, r: &Run) -> bool {
    r.role == "leader" && n.child_count == 0
}

/// Whether work under this task goes on: an agent is at it, or the next step starts by itself.
pub(crate) fn goes_on_below(d: &Data, n: &Node) -> bool {
    working_below(d, n)
        || (d.nodes.iter()).any(|x| {
            let below = || d.is_under(&x.id, &n.id);
            (x.id != n.id && x.display_state == "ready" && !worked_on(d, x) && below())
                || (is_next(d, x) && (x.id == n.id || below()))
        })
}

/// A part whose subtasks are all done: the scheduler takes it on by itself.
fn is_next(d: &Data, x: &Node) -> bool {
    x.display_state == "todo"
        && x.parent_id.is_some()
        && done_of(d, x).is_some_and(|(done, of)| done == of)
}

/// Whether any run under this task works. Children the store has not read yet count as working.
fn busy_below(d: &Data, n: &Node) -> bool {
    if n.child_count == 0 {
        return false;
    }
    d.children(&n.id).next().is_none() || working_below(d, n)
}

fn working_below(d: &Data, n: &Node) -> bool {
    d.runs.values().any(|r| {
        live(r)
            && !idle(r)
            && r.task_id
                .as_deref()
                .is_some_and(|t| t != n.id && d.is_under(t, &n.id))
    })
}

/// The protocol's terminal run states (transitions.ts): an interrupted run has ended too.
pub(super) fn live(r: &Run) -> bool {
    r.ended_at.is_none() && !matches!(r.state.as_str(), "exited" | "killed" | "interrupted")
}

/// How many of `n`'s own subtasks are done, and of how many: the parts of its bar (`status_mark::steps`). The
/// daemon's count takes in every level below, so it said 2/3 over a bar of two parts.
#[must_use]
pub fn done_of(d: &Data, n: &Node) -> Option<(u32, u32)> {
    if n.badges.total == 0 {
        return None;
    }
    let (mut done, mut total) = (0, 0);
    for status in d.children(&n.id).filter_map(|c| counting(d, c)) {
        total += 1;
        done += u32::from(status == Status::Done);
    }
    (total > 0).then_some((done, total))
}

/// The status of a task that is part of the work, else none. One being archived still counts as what
/// it was, so that no bar or number moves before it is gone.
#[must_use]
pub fn counting(d: &Data, n: &Node) -> Option<Status> {
    let status = Status::kept(d, n);
    let gone = matches!(
        status,
        Status::Cancelled | Status::Option | Status::Archived
    );
    (!gone).then_some(status)
}

#[cfg(test)]
#[path = "status_tests.rs"]
mod tests;
