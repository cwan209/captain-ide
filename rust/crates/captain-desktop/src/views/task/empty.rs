//! The terminal column when there is no run to show: queued, a draft, or a task nobody started.
//! A draft is in one of three states (#589, Luke 12/21): its plan is written (subtasks under it,
//! or a review waiting) and the only thing left is to review and approve it; someone is writing
//! it; or nobody has been asked yet. Only the last one offers to ask for a plan. The tree's leader
//! writes it, not Captain (Luke 12/21): the button starts that leader on the draft.

use std::time::Instant;

use gpui_kit::component::{Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Hsla, SharedString, TestSupportExt as _, div};
use serde_json::json;

use super::menu::calls::Call;
use crate::app::nav;
use crate::app::routes::Route;
use crate::store::model::{Data, Node, ago};
use crate::ui::parts;
use crate::ui::tone::Tone;
use crate::views::standing::held_by;
use crate::views::status::{Status, goes_on_below};
use crate::{t, tf};

/// What the column says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Empty {
    Queued,
    Draft(Draft),
    /// Nobody has to start it: what it waits for, or that it starts by itself.
    ByItself(String),
    Idle,
    /// Archived or deleted: a link to it can be older than that.
    Gone,
}

/// Where a draft tree's plan stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Draft {
    /// Written: `subtasks` under the root, `review` when a plan review waits in Needs you.
    Ready {
        subtasks: usize,
        review: bool,
    },
    /// Its leader is writing it (`status` from its agent status, when known), or it was asked
    /// for from this page `secs` ago and the leader has not shown up yet.
    Planning {
        secs: Option<u64>,
        status: Option<String>,
    },
    /// Written and handed in, and a plan check reads it.
    Checking,
    /// Its leader changes a plan that has `subtasks` already.
    Changing {
        subtasks: usize,
    },
    /// Its leader ended before it handed the plan in.
    Stopped,
    NoPlan,
    /// A task added under a plan approved before: it is approved on its own, from its row.
    Added,
}

/// `asked` is when this page asked for the plan, if it did.
#[must_use]
pub fn kind(data: &Data, node: Option<&Node>, queued: bool, asked: Option<Instant>) -> Empty {
    let Some(root) = node.and_then(|n| data.node(data.root_of(&n.id))) else {
        return if data.loaded {
            Empty::Gone
        } else {
            Empty::Idle
        };
    };
    if queued {
        Empty::Queued
    } else if root.phase != "draft" && node.is_some_and(|n| added(data, n)) {
        Empty::Draft(Draft::Added)
    } else if root.phase == "draft" || node.is_some_and(|n| n.phase == "draft") {
        Empty::Draft(draft(data, root, asked))
    } else {
        node.and_then(|n| versions(data, n).or_else(|| by_itself(data, n)))
            .map_or(Empty::Idle, Empty::ByItself)
    }
}

/// Its eval waits for a pick: "start a run" stood right under the card that says nothing goes on
/// before that (exploratory, 12/25).
fn versions(data: &Data, n: &Node) -> Option<String> {
    data.waits_for_pick(&n.id).then(|| {
        t!(
            "选了版本之后，它的 agent 会在这里接着做。",
            "Once you pick a version, its agent goes on here."
        )
        .to_owned()
    })
}

/// How an approved task without an agent gets one, when that needs nobody. Right after a plan was
/// approved every page told the person to start it by hand, while a model picked its lessons for
/// 6 s and more (exploratory, 12/24). An approved task of its own can be one only the person starts.
fn by_itself(data: &Data, n: &Node) -> Option<String> {
    if n.intent != "todo" || data.run_of(n).is_some() || Status::of(data, n) == Status::NeedsYou {
        return None;
    }
    let parent = data.children(&n.id).next().is_some();
    if parent && n.parent_id.is_some() {
        return Some(
            t!(
                "这一部分由它下面的子任务来做，自己没有 agent。",
                "The subtasks below do this part; it has no agent of its own."
            )
            .to_owned(),
        );
    }
    if !parent && n.parent_id.is_none() {
        return None;
    }
    if let Some(held) = held_by(data, n) {
        return Some(tf!(
            "{held}。轮到它时会自动开始。",
            "{held}. It starts by itself when its turn comes."
        ));
    }
    let starts = n.display_state == "ready" || (parent && goes_on_below(data, n));
    starts.then(|| {
        t!(
            "它会自动开始，不用你启动。",
            "It starts by itself; you need not start it."
        )
        .to_owned()
    })
}

/// Whether `n` is a draft whose parent is approved: nothing will ask the person about it.
fn added(data: &Data, n: &Node) -> bool {
    n.phase == "draft"
        && !data
            .asks()
            .any(|a| a.kind == "plan_review" && a.task_id.as_deref() == Some(&n.id))
        && n.parent_id
            .as_deref()
            .and_then(|p| data.node(p))
            .is_some_and(|p| p.phase != "draft")
}

fn draft(data: &Data, root: &Node, asked: Option<Instant>) -> Draft {
    let subtasks = data.children(&root.id).count();
    let review = data.asks().any(|a| {
        a.kind == "plan_review"
            && a.task_id
                .as_deref()
                .is_some_and(|t| data.root_of(t) == root.id)
    });
    let run = (root.leader_run_id.as_ref()).and_then(|id| data.runs.get(id));
    let leader = run.filter(|r| r.ended_at.is_none());
    if data.plan_checking(&root.id) {
        Draft::Checking
    } else if subtasks > 0 && data.plan_in_work(&root.id) {
        Draft::Changing { subtasks }
    } else if run.is_some() && leader.is_none() && !review {
        Draft::Stopped
    } else if subtasks > 0 || review {
        Draft::Ready { subtasks, review }
    } else if leader.is_some() || asked.is_some() {
        Draft::Planning {
            secs: asked.map(|at| at.elapsed().as_secs()),
            status: leader.and_then(|r| r.agent_status.clone()),
        }
    } else {
        Draft::NoPlan
    }
}

/// Who is writing the plan, since when, and what it is doing.
fn planning_line(secs: Option<u64>, status: Option<&str>) -> String {
    let since = secs.map_or_else(String::new, |s| {
        tf!(
            "（{}请的）",
            " (asked {})",
            ago(i64::try_from(s).unwrap_or(i64::MAX))
        )
    });
    let doing = match status {
        Some("blocked") => t!(
            "它在等你回答，看「等你处理」。",
            "It is waiting for your answer in Needs you. "
        ),
        Some("idle" | "done") => t!("它这一轮停下了。", "It has stopped for now. "),
        Some("working") => t!("它正在工作。", "It is working. "),
        _ => "",
    };
    tf!(
        "负责人正在写计划{}。{}写好后子任务会出现在侧栏，到「计划」页审阅、批准后才运行。",
        "The leader is writing the plan{}. {}The subtasks show in the sidebar when it's done; review and approve it on the Plan page before anything runs.",
        since,
        doing
    )
}

/// What a draft says whose plan is there but not ready for the person: it said "written, approve
/// it" right under "Writing plan" (Mac mini 12/22).
fn moving_line(state: &Draft) -> Option<String> {
    Some(match state {
        Draft::Checking => t!(
            "计划写好了，正在检查；检查完再请你批准。",
            "The plan is written and being checked; you approve it after that."
        )
        .to_owned(),
        Draft::Changing { subtasks } => tf!(
            "负责人还在改计划，现在有 {subtasks} 个子任务；停下来后再请你批准。",
            "The leader is still changing the plan ({subtasks} subtasks so far); you approve it once it stops."
        ),
        Draft::Stopped => t!(
            "负责人停下来了，计划还没交上来。给它发消息，或到「计划」页点「让它继续」，它会接着写。",
            "The leader stopped and has not handed in the plan. Send it a message, or press “Let it go on” on the Plan page."
        )
        .to_owned(),
        Draft::Added => t!(
            "这是后加的任务，还是草稿，不会自己开始。在「计划」页右键它：先「编辑说明、完成条件」，再「批准并开始」。",
            "This task was added later and is still a draft: it won't start by itself. On the Plan page right-click it: “Edit brief, acceptance criteria”, then “Approve and start”."
        )
        .to_owned(),
        _ => return None,
    })
}

/// What a draft with its plan written says.
fn ready_line(subtasks: usize, review: bool) -> String {
    let what = if subtasks > 0 {
        tf!(
            "计划已写好：{} 个子任务。",
            "The plan is written: {} subtasks. ",
            subtasks
        )
    } else {
        t!("计划已写好。", "The plan is written. ").to_string()
    };
    let next = if review {
        t!(
            "它在「等你处理」里等你审阅：看过、批准后才开始运行。",
            "It waits for your review in Needs you: nothing runs until you approve it."
        )
    } else {
        t!(
            "到「计划」页看过、批准后才开始运行。",
            "Review it on the Plan page; nothing runs until you approve it."
        )
    };
    format!("{what}{next}")
}

/// Starts the draft tree's leader, which writes the plan and leads the tree once it is approved.
#[must_use]
pub fn plan_request(root: &Node) -> Call {
    Call::new(
        "run.start",
        json!({"taskId": root.id, "role": "leader"}),
        t!(
            "负责人已开始写计划：写好后在「计划」页和「等你处理」里审",
            "The leader is writing the plan: review it on the Plan page and in Needs you when it's done"
        ),
    )
}

/// A one-line bar over a live terminal when the draft's plan is written: the leader that wrote
/// it stays live, so its terminal is shown and the column's own Review plan button never is.
pub fn review_bar(
    empty: &Empty,
    on_review: impl Fn(&mut App) + 'static,
    cx: &App,
) -> Option<AnyElement> {
    let Empty::Draft(state) = empty else {
        return None;
    };
    let line = match state {
        Draft::Ready { subtasks, review } => ready_line(*subtasks, *review),
        other => moving_line(other)?,
    };
    // Black asks for the person: not while the line says the plan is still being worked on.
    let button = if matches!(state, Draft::Ready { .. }) {
        parts::primary("task-plan-review", t!("审阅计划", "Review plan"))
    } else {
        parts::secondary("task-plan-review", t!("看计划", "See the plan"), cx)
    };
    Some(
        h_flex()
            .id("term-draft-bar")
            .test_support()
            .aria_label(SharedString::from(line.clone()))
            .px_2()
            .py_1()
            .gap_2()
            .border_b_1()
            .border_color(Tone::Border.hsla(cx))
            .child(
                // Wraps: in a narrow window it pushed the button out (Mac mini 12/22).
                div()
                    .flex_1()
                    .min_w_0()
                    .whitespace_normal()
                    .text_sm()
                    .text_color(Tone::Muted.hsla(cx))
                    .child(line),
            )
            .child(button.xsmall().on_click(move |_, _, cx| on_review(cx)))
            .into_any_element(),
    )
}

/// The column's element. `on_plan` asks for the plan, `on_review` opens the Plan tab.
pub fn view(
    empty: Empty,
    on_plan: impl Fn(&mut App) + 'static,
    on_review: impl Fn(&mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let muted = Tone::Muted.hsla(cx);
    match empty {
        Empty::Queued => div()
            .id("term-queued")
            .test_support()
            .size_full()
            .p_4()
            .text_color(muted)
            .child(t!(
                "排队中：agent 一启动，终端就接上",
                "Queued: the terminal attaches as soon as the agent starts"
            ))
            .into_any_element(),
        Empty::Draft(state) => {
            let (line, button) = match state {
                Draft::Ready { subtasks, review } => (
                    ready_line(subtasks, review),
                    Some(
                        parts::primary("task-plan-review", t!("审阅计划", "Review plan"))
                            .on_click(move |_, _, cx| on_review(cx)),
                    ),
                ),
                Draft::Planning { secs, status } => (planning_line(secs, status.as_deref()), None),
                Draft::Added | Draft::Stopped => (
                    moving_line(&state).unwrap_or_default(),
                    Some(
                        parts::primary("task-plan-review", t!("去计划页", "Open the plan"))
                            .on_click(move |_, _, cx| on_review(cx)),
                    ),
                ),
                Draft::Checking | Draft::Changing { .. } => {
                    (moving_line(&state).unwrap_or_default(), None)
                }
                Draft::NoPlan => (
                    t!(
                        "这是草稿，还没有计划。先做计划，你在「计划」页批准后才会开始运行。",
                        "This is a draft with no plan yet. It gets a plan first and only runs after you approve it on the Plan page."
                    )
                    .to_string(),
                    Some(
                        parts::primary("task-plan-ask", t!("让负责人做计划", "Have the leader plan it"))
                            .on_click(move |_, _, cx| on_plan(cx)),
                    ),
                ),
            };
            v_flex()
                .id("term-draft")
                .test_support()
                .size_full()
                .p_4()
                .gap_3()
                .child(
                    div()
                        .id("term-draft-line")
                        .test_support()
                        .aria_label(SharedString::from(line.clone()))
                        .text_color(muted)
                        .child(line),
                )
                .children(button.map(|b| div().child(b)))
                .into_any_element()
        }
        Empty::Gone => v_flex()
            .id("term-gone")
            .test_support()
            .size_full()
            .p_4()
            .gap_3()
            .child(div().text_color(muted).child(t!(
                "这个任务已经归档或删除了。归档的可以在「归档」页找到、恢复。",
                "This task was archived or deleted. An archived one is on the Archive page, where it can be restored."
            )))
            .child(
                div().child(
                    parts::secondary("term-gone-archive", t!("去归档页", "Open the archive"), cx)
                        .on_click(|_, _, cx| nav::go(Route::Archive, cx)),
                ),
            )
            .into_any_element(),
        Empty::ByItself(line) => nobody_yet(line, muted),
        Empty::Idle => nobody_yet(
            t!(
                "还没有运行：右键任务 → 启动运行",
                "Not run yet: right-click the task → Start run"
            )
            .to_owned(),
            muted,
        ),
    }
}

fn nobody_yet(line: String, muted: Hsla) -> AnyElement {
    div()
        .id("term-empty")
        .test_support()
        .aria_label(SharedString::from(line.clone()))
        .size_full()
        .p_4()
        .text_color(muted)
        .child(line)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::model::{Ask, Run};
    use crate::store::picks;
    use crate::views::task::fixtures::{dep, node, tree, with_run};
    use serde_json::json;

    #[test]
    fn the_plan_request_starts_the_trees_leader() {
        let root = Node {
            id: "t_1".into(),
            ..Node::default()
        };
        let call = plan_request(&root);
        assert_eq!(call.method, "run.start");
        assert_eq!(call.params, json!({"taskId": "t_1", "role": "leader"}));
    }

    fn draft_root() -> Data {
        let mut d = Data::default();
        d.nodes.push(Node {
            id: "t_1".into(),
            title: "KV 缓存".into(),
            phase: "draft".into(),
            ..Node::default()
        });
        d
    }

    #[test]
    fn a_draft_says_where_its_plan_stands() {
        let mut d = draft_root();
        let root = d.node("t_1").cloned();
        assert_eq!(
            kind(&d, root.as_ref(), false, None),
            Empty::Draft(Draft::NoPlan)
        );
        assert!(matches!(
            kind(&d, root.as_ref(), false, Some(Instant::now())),
            Empty::Draft(Draft::Planning { .. })
        ));
        // A review waiting counts as written, even for a one-step plan with no subtasks.
        d.loose_asks.push(Ask {
            id: "a_p".into(),
            task_id: Some("t_1".into()),
            kind: "plan_review".into(),
            state: "open".into(),
            ..Ask::default()
        });
        assert_eq!(
            kind(&d, root.as_ref(), false, Some(Instant::now())),
            Empty::Draft(Draft::Ready {
                subtasks: 0,
                review: true
            })
        );
        d.loose_asks.clear();
        // The leader started from another client: its status, no button.
        d.runs.insert(
            "r_l".into(),
            Run {
                id: "r_l".into(),
                role: "leader".into(),
                agent_status: Some("blocked".into()),
                ..Run::default()
            },
        );
        if let Some(n) = d.nodes.iter_mut().find(|n| n.id == "t_1") {
            n.leader_run_id = Some("r_l".into());
        }
        let root = d.node("t_1").cloned();
        assert_eq!(
            kind(&d, root.as_ref(), false, None),
            Empty::Draft(Draft::Planning {
                secs: None,
                status: Some("blocked".into())
            })
        );
        d.nodes.push(Node {
            id: "t_2".into(),
            parent_id: Some("t_1".into()),
            phase: "draft".into(),
            ..Node::default()
        });
        let child = d.node("t_2").cloned();
        assert_eq!(
            kind(&d, child.as_ref(), false, None),
            Empty::Draft(Draft::Ready {
                subtasks: 1,
                review: false
            })
        );
        // Stopped half-way: what is there was called a written plan (exploratory, 12/24).
        let ended = Some("2026-12-24T14:00:00.000Z".to_owned());
        if let Some(r) = d.runs.get_mut("r_l") {
            r.ended_at = ended;
        }
        assert_eq!(
            kind(&d, child.as_ref(), false, None),
            Empty::Draft(Draft::Stopped)
        );
        // The plan was approved and this one added after: no plan waits, only this task.
        if let Some(n) = d.nodes.iter_mut().find(|n| n.id == "t_1") {
            n.phase = "approved".into();
        }
        assert_eq!(
            kind(&d, child.as_ref(), false, None),
            Empty::Draft(Draft::Added)
        );
    }

    #[test]
    fn a_task_that_starts_by_itself_does_not_ask_to_be_started() {
        let mut d = tree();
        let says = |d: &Data, id: &str| match kind(d, d.node(id), false, None) {
            Empty::ByItself(line) => line,
            other => format!("{other:?}"),
        };
        let mut ready = |id: &str| {
            for n in d.nodes.iter_mut().filter(|n| n.id == id) {
                n.display_state = "ready".into();
            }
        };
        ready("t_3");
        assert_eq!(says(&d, "t_1"), "它会自动开始，不用你启动。");
        assert_eq!(says(&d, "t_3"), "它会自动开始，不用你启动。");
        assert_eq!(
            says(&d, "t_2"),
            "这一部分由它下面的子任务来做，自己没有 agent。"
        );
        d.deps = vec![dep("t_2", "t_3")];
        assert_eq!(says(&d, "t_3"), "等「任务t_2」。轮到它时会自动开始。");
        // Stopped, or on its own: only the person starts it.
        with_run(&mut d, "t_3", "r_3", "opus");
        assert_eq!(says(&d, "t_3"), "Idle");
        d.nodes.push(node("t_9", None));
        assert_eq!(says(&d, "t_9"), "Idle");
        d.picks = vec![picks::ask(picks::Row {
            task_id: "t_9".into(),
            ..picks::Row::default()
        })];
        assert_eq!(says(&d, "t_9"), "选了版本之后，它的 agent 会在这里接着做。");
    }
}
