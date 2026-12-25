//! The bar over the task page: its tabs, how the last call went, and what acts on the whole task.

use std::rc::Rc;

use gpui_kit::component::{Sizable as _, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{Context, SharedString, div};

use super::TaskPage;
use crate::app::nav;
use crate::app::routes::{Route, TaskTab};
use crate::app::tab_keys;
use crate::store::model::usd;
use crate::t;
use crate::ui::menu::{Pick, choose};
use crate::ui::parts;
use crate::ui::tone::Tone;
use crate::views::sidebar::menu::{self, Say};
use crate::views::task::menu::Item;
use crate::views::task::menu::calls::ui_menu;
use crate::views::tree;

impl TaskPage {
    pub(super) fn tabs(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let sel = self.selected(cx);
        h_flex()
            .id("task-tabs")
            // At 700 px the last button was cut off (exploratory test 12/22).
            .flex_wrap()
            .gap_1()
            .px_2()
            .py_1()
            .border_b_1()
            .border_color(Tone::Border.hsla(cx))
            .children(TaskTab::shown(self.is_main()).map(|t| {
                let id = sel.clone();
                let id_ = SharedString::from(format!("tab-{t:?}").to_lowercase());
                let b = if t == self.tab.in_bar() {
                    parts::primary(id_, t.label())
                } else {
                    parts::quiet(id_, t.label())
                };
                b.when_some(tab_keys::show(t, self.is_main()), |b, key| {
                    b.tooltip_with_action(t.label(), &key, None)
                })
                .on_click(move |_, _, cx| {
                    nav::go(
                        Route::Task {
                            id: id.clone(),
                            tab: t,
                        },
                        cx,
                    );
                })
            }))
            // The last call's outcome sits in the tab bar, so it never pushes the panes down
            // (a row that appears above them moved the tree under the pointer).
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .children(self.notice_line(cx)),
            )
            .child(
                h_flex()
                    .gap_1()
                    .ml_auto()
                    .children(self.stop_button(&sel, cx))
                    .child(
                        parts::secondary(
                            "task-editor",
                            t!("在编辑器打开", "Open in editor"),
                            cx,
                        )
                        .tooltip(t!(
                            "用你的编辑器打开这个任务的代码；旁边或代码页里开着文件时，停在那个文件你点过或看到的那一行",
                            "Open this task's code in your editor; with a file open here or in the Code tab, at the line you clicked or are looking at"
                        ))
                        .on_click(cx.listener(|this, _, _, cx| this.open_in_editor(cx))),
                    )
            // In the terminal every key goes to the agent, so this is the way to the picture of all
            // of it from here (#604).
            .children((!self.is_main()).then(|| {
                let id = sel.clone();
                parts::secondary("task-tree", t!("在任务树里看", "Show in tree"), cx)
                    .on_click(move |_, _, cx| tree::picture::show(&id, cx))
            }))
            )
    }

    /// The pages inside 结果, under the bar while one of them shows. In the same place on all three,
    /// so the next click is where the last one was.
    pub(super) fn result_pages(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        if self.tab.in_bar() != TaskTab::Result {
            return None;
        }
        let task = self.selected(cx);
        let spent = self.store.read(cx).data().node(&task).map(|n| &n.badges);
        // What it cost is the first thing people open the report for.
        let spent = spent
            .filter(|b| b.cost_usd > 0.)
            .map(|b| usd(b.cost_usd, b.cost_is_estimate));
        let pages = TaskTab::RESULTS.map(|t| {
            let id = match t {
                TaskTab::Result => "result-output".into(),
                t => SharedString::from(format!("tab-{t:?}").to_lowercase()),
            };
            let label = match &spent {
                Some(spent) if t == TaskTab::Report => format!("{} {spent}", t.inner_label()),
                _ => t.inner_label().to_owned(),
            };
            let b = if t == self.tab {
                parts::secondary(id, label, cx)
            } else {
                parts::quiet(id, label)
            };
            let id = task.clone();
            b.small().on_click(move |_, _, cx| {
                let id = id.clone();
                nav::go(Route::Task { id, tab: t }, cx);
            })
        });
        Some(
            h_flex()
                .id("result-pages")
                .flex_wrap()
                .gap_1()
                .px_2()
                .pt_2()
                .children(pages),
        )
    }

    /// Stopping was only in the right-click menu (Mac mini 12/22), and nothing on the page of a
    /// paused task said how to go on (12/23). The same question and call.
    fn stop_button(&self, id: &str, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let d = self.store.read(cx).data();
        let n = d.node(id)?;
        let menu = ui_menu(d, n);
        let (what, item) = [Item::Stop, Item::Resume].into_iter().find_map(|what| {
            let item = menu
                .items()
                .find(|i| i.id == what.id() && i.why_disabled.is_none())?;
            Some((what, item.clone()))
        })?;
        let page = cx.entity().downgrade();
        let say: Say = Rc::new(move |text, failed, cx| {
            let _ = page.update(cx, |p, cx| p.say(text, failed, cx));
        });
        let (store, task) = (self.store.clone(), id.to_owned());
        let pick: Pick = Rc::new(move |_, window, cx| {
            menu::pick(&say, &store, &task, what, window, cx);
        });
        Some(
            parts::secondary(
                if what == Item::Stop {
                    "task-stop"
                } else {
                    "task-resume"
                },
                what.label(),
                cx,
            )
            .on_click(move |_, window, cx| choose(&item, &pick, window, cx)),
        )
    }
}
