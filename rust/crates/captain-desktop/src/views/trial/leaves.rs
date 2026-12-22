//! 评测 on a task with subtasks: only a task without any can be evaluated, so this lists those
//! under it, each with what an eval of it would be good for now.

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, FontWeight, IntoElement, SharedString, div, px};

use super::cards::muted;
use super::page::TrialPage;
use crate::app::nav;
use crate::app::routes::{Route, TaskTab};
use crate::store::model::{Data, Node};
use crate::t;
use crate::ui::parts;
use crate::views::status::Status;
use crate::views::status_mark::StatusMark;

const LIST_W: f32 = 640.0;

/// Every task without subtasks under `id`, in tree order.
pub(super) fn under<'a>(d: &'a Data, id: &'a str) -> Vec<&'a Node> {
    let mut out = Vec::new();
    for n in d.children(id) {
        if d.children(&n.id).next().is_some() {
            out.extend(under(d, &n.id));
        } else {
            out.push(n);
        }
    }
    out
}

/// The task's newest eval speaks first, then what the task's own state allows.
fn meta(trial: Option<&str>, task: Status) -> &'static str {
    match (trial, task) {
        (Some("running"), _) => t!("评测在跑", "Eval running"),
        (Some("picked"), _) => t!("已经选过", "Picked"),
        (Some(_), _) => t!("有评测结果", "Has eval results"),
        (None, Status::Done) => t!("做完了，可以拿来比较", "Done, can be compared with"),
        (None, Status::Running | Status::Verifying) => {
            t!(
                "正在做，做完才能评测",
                "At work, evaluate it when it is done"
            )
        }
        (None, _) => t!("可以评测", "Can be evaluated"),
    }
}

impl TrialPage {
    pub(super) fn leaves(&self, d: &Data, cx: &mut Context<Self>) -> impl IntoElement {
        let root = self.state.task.clone().unwrap_or_default();
        let rows: Vec<AnyElement> = under(d, &root)
            .into_iter()
            .map(|n| {
                let status = Status::of(d, n);
                let to = Route::Task {
                    id: n.id.clone(),
                    tab: TaskTab::Trial,
                };
                let mark = SharedString::from(format!("eval-leaf-mark-{}", n.id));
                parts::row(SharedString::from(format!("eval-leaf-{}", n.id)), false, cx)
                    .py_2()
                    .child(
                        h_flex()
                            .flex_none()
                            .w(px(18.0))
                            .child(StatusMark::new(mark, status)),
                    )
                    .child(div().flex_1().min_w_0().truncate().child(n.title.clone()))
                    .child(muted(meta(self.state.newest_of(&n.id), status), cx))
                    .on_click(move |_, _, cx| nav::go(to.clone(), cx))
                    .into_any_element()
            })
            .collect();
        v_flex()
            .w_full()
            .max_w(px(LIST_W))
            .mx_auto()
            .gap_2()
            .child(
                div()
                    .text_xl()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(t!("选一个任务来评测", "Pick a task to evaluate")),
            )
            .child(muted(
                t!(
                    "把同一个任务交给几个模型各做一遍，比验收、花费和改动。只有没有子任务的任务能评测。",
                    "Several models each do the same task; compare checks, cost and changes. Only a task without subtasks can be evaluated."
                ),
                cx,
            ))
            .children(rows)
    }
}
