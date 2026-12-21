//! The terminal column when there is no run to show: queued, a draft waiting for its plan, or a
//! task nobody started. A draft gets one primary action (#589): nothing plans a 先做计划 task by
//! itself, Captain writes plans, so the button asks Captain to plan this tree.

use gpui_kit::component::Disableable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::v_flex;
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, TestSupportExt as _, div};
use serde_json::json;

use super::menu::calls::Call;
use crate::store::model::{Data, Node};
use crate::ui::tone::Tone;
use crate::views::captain::trust::trust_ask;
use crate::views::captain::view::captain_run;
use crate::{t, tf};

/// What the column says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Empty {
    Queued,
    /// The tree is still a draft: its plan comes first.
    Draft,
    Idle,
}

#[must_use]
pub fn kind(data: &Data, node: Option<&Node>, queued: bool) -> Empty {
    let root = node.and_then(|n| data.node(data.root_of(&n.id)));
    if queued {
        Empty::Queued
    } else if root.is_some_and(|r| r.phase == "draft") || node.is_some_and(|n| n.phase == "draft") {
        Empty::Draft
    } else {
        Empty::Idle
    }
}

/// The words to Captain, into its live terminal or starting it. They name the task's id because
/// Captain works through `capi`; the person reads only the title on the button.
#[must_use]
pub fn plan_request(data: &Data, root: &Node) -> Call {
    let text = tf!(
        "请给任务「{}」（{}）做计划：写进它的计划页，需要拆就拆成子任务，写好后交给我在「等你」里审。",
        "Please plan task “{}” ({}): write it into its plan page, split it into subtasks if needed, and when done hand it to me for review in Needs you.",
        root.title,
        root.id
    );
    // Held at Claude's trust check, run.send to the held run was lost: captain.send keeps it.
    let live = captain_run(data).filter(|_| trust_ask(data).is_none());
    match live {
        Some(run) => Call::new(
            "run.send",
            json!({"id": run, "text": text}),
            t!(
                "已请 Captain 做计划：写好后在「计划」页和「等你」里审",
                "Asked Captain to plan: review it on the Plan page and in Needs you when it's written"
            ),
        ),
        None => Call::new(
            "captain.send",
            json!({"text": text}),
            t!(
                "已请 Captain 做计划（Captain 正在启动）：写好后在「计划」页和「等你」里审",
                "Asked Captain to plan (Captain is starting): review it on the Plan page and in Needs you when it's written"
            ),
        ),
    }
}

/// The column's element; `on_plan` runs when the draft's button is pressed, which is off once
/// `asked`.
pub fn view(
    empty: Empty,
    asked: bool,
    on_plan: impl Fn(&mut App) + 'static,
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
            .child(t!("排队中：agent 一启动，终端就接上", "Queued: the terminal attaches as soon as the agent starts"))
            .into_any_element(),
        Empty::Draft => v_flex()
            .id("term-draft")
            .test_support()
            .size_full()
            .p_4()
            .gap_3()
            .child(
                div()
                    .text_color(muted)
                    .child(t!("这是草稿：先做计划，你在「计划」页批准后才会开始运行。", "This is a draft: it gets a plan first and only runs after you approve it on the Plan page.")),
            )
            .child(
                div().child(
                    Button::new("task-plan-ask")
                        .label(if asked {
                            t!("已请 Captain 做计划", "Asked Captain to plan")
                        } else {
                            t!("让 Captain 做计划", "Ask Captain to plan")
                        })
                        .primary()
                        .disabled(asked)
                        .on_click(move |_, _, cx| on_plan(cx)),
                ),
            )
            .into_any_element(),
        Empty::Idle => div()
            .id("term-empty")
            .test_support()
            .size_full()
            .p_4()
            .text_color(muted)
            .child(t!("还没有运行：右键任务 → 启动运行", "Not run yet: right-click the task → Start run"))
            .into_any_element(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::model::{Ask, Run};

    #[test]
    fn a_plan_request_to_captain_held_at_trust_waits_for_it() {
        let root = Node {
            id: "t_1".into(),
            title: "改 README".into(),
            ..Node::default()
        };
        let mut d = Data::default();
        d.runs.insert(
            "r_cap".into(),
            Run {
                id: "r_cap".into(),
                role: "captain".into(),
                ..Run::default()
            },
        );
        assert_eq!(plan_request(&d, &root).method, "run.send");
        d.loose_asks.push(Ask {
            id: "a_t".into(),
            body: "Claude has not been trusted in the workspace /w, so Captain cannot start."
                .into(),
            state: "open".into(),
            route_to: "user".into(),
            ..Ask::default()
        });
        let call = plan_request(&d, &root);
        assert_eq!(call.method, "captain.send");
        assert!(
            call.params["text"]
                .as_str()
                .unwrap_or_default()
                .contains("t_1")
        );
    }
}
