//! Which tasks a verifier checks by itself (Luke 12/25: only what matters, then the whole once; and one
//! switch that checks every task again). The rest is finished by its tests.

use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, SharedString, TestSupportExt as _, div};
use serde_json::json;

use super::super::actions::Action;
use super::super::data::{PlanData, PlanNode};
use super::ops::update;
use super::rows::TaskRow;
use super::view::{TableEvent, TaskTable};
use crate::ui::parts;
use crate::ui::tone::Tone;
use crate::{t, tf};

const OWN: &str = "own";
const ALL: &str = "all";
/// Only the marked ones.
const KEY: &str = "key";

fn all(d: &PlanData) -> bool {
    d.root().is_some_and(|r| r.verify.as_deref() == Some(ALL))
}

/// Marked for a check of its own.
fn own(n: &PlanNode) -> bool {
    n.verify.as_deref() == Some(OWN)
}

/// The switch over the tasks.
fn check_all(root: &PlanNode, on: bool) -> Action {
    let ok = if on {
        t!("每个任务都会单独验收", "Every task gets a check of its own")
    } else {
        t!(
            "只有标出的任务单独验收，最后整体验收一次",
            "Only the marked tasks get a check of their own, and the whole gets one at the end"
        )
    };
    update(
        root,
        t!("改「全部验收」", "Change “Check every task”").into(),
        ok.into(),
        &json!({"verify": if on { ALL } else { KEY }}),
    )
}

fn check_own(n: &PlanNode) -> Action {
    let on = !own(n);
    let ok = if on {
        t!("它会单独验收", "It gets a check of its own")
    } else {
        t!("它测试通过就算完成", "It is done once its tests pass")
    };
    update(
        n,
        tf!("改「{}」的验收", "Change the check of “{}”", n.title),
        ok.into(),
        &json!({"verify": if on { OWN } else { KEY }}),
    )
}

impl TaskTable {
    /// Beside the count of tasks. One task alone is the whole, which always gets its check.
    pub(super) fn check_all_box(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let several = self.rows.iter().any(|r| r.leaf);
        let open = self.data.root().is_some_and(|r| r.intent != "done");
        (several && open).then(|| {
            Checkbox::new("table-check-all")
                // Its baseline would be the foot of the box, which puts the words below the heading.
                .self_center()
                .label(t!("全部验收", "Check every task"))
                .checked(all(&self.data))
                .tooltip(t!(
                    "每个任务做完都让验收 agent 单独看一遍：更稳，也更慢更贵。不开时，只看标了「单独验收」的，最后再整体看一遍",
                    "A verifier looks at every task when it is done: safer, slower and dearer. Without it, only at those marked “own check”, and at the whole at the end"
                ))
                .on_click(cx.listener(|t, on: &bool, _, cx| {
                    if let Some(root) = t.data.root() {
                        cx.emit(TableEvent::Edit(check_all(root, *on).into()));
                    }
                }))
                .into_any_element()
        })
    }

    /// Beside its title.
    pub(super) fn own_check_mark(&self, r: &TaskRow, cx: &Context<Self>) -> Option<AnyElement> {
        let marked = self.data.node(&r.id).is_some_and(own);
        (marked && !all(&self.data)).then(|| {
            div()
                .id(SharedString::from(format!("table-own-check-{}", r.id)))
                .test_support()
                .flex_none()
                .px_1p5()
                .rounded_md()
                .text_xs()
                .bg(Tone::Surface.hsla(cx))
                .text_color(Tone::Muted.hsla(cx))
                .child(t!("单独验收", "Own check"))
                .tooltip(parts::whole(t!(
                    "出错代价大，做完就让验收 agent 单独看一遍",
                    "A mistake here costs a lot, so a verifier looks at it as soon as it is done"
                )))
                .into_any_element()
        })
    }

    /// Among the settings of an opened task.
    pub(super) fn own_check_cell(&self, r: &TaskRow, cx: &Context<Self>) -> Option<AnyElement> {
        let tid = r.id.clone();
        let marked = self.data.node(&r.id).is_some_and(own);
        (r.leaf && !all(&self.data)).then(|| {
            div()
                .id(SharedString::from(format!("table-check-{}", r.id)))
                .test_support()
                .cursor_pointer()
                .text_color(if marked {
                    Tone::Text.hsla(cx)
                } else {
                    Tone::Muted.hsla(cx)
                })
                .child(if marked {
                    t!("单独验收", "own check")
                } else {
                    t!("靠测试", "by its tests")
                })
                .on_click(cx.listener(move |t, _, _, cx| {
                    if let Some(n) = t.data.node(&tid) {
                        cx.emit(TableEvent::Edit(check_own(n).into()));
                    }
                }))
                .into_any_element()
        })
    }
}
