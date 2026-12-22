//! The bar over the task page: its tabs, how the last call went, and what acts on the whole task.

use std::rc::Rc;

use gpui_kit::component::h_flex;
use gpui_kit::prelude::*;
use gpui_kit::{Context, SharedString, TestSupportExt as _, div};

use super::TaskPage;
use crate::app::nav;
use crate::app::routes::{Route, TaskTab};
use crate::t;
use crate::ui::menu::{Pick, choose};
use crate::ui::parts;
use crate::ui::tone::Tone;
use crate::views::sidebar::menu::{self, Say};
use crate::views::task::menu::Item;
use crate::views::task::menu::calls::ui_menu;

impl TaskPage {
    pub(super) fn tabs(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let sel = self.selected(cx);
        h_flex()
            .id("task-tabs")
            .gap_1()
            .px_2()
            .py_1()
            .border_b_1()
            .border_color(Tone::Border.hsla(cx))
            .children(TaskTab::ALL.map(|t| {
                let id = sel.clone();
                let id_ = SharedString::from(format!("tab-{t:?}").to_lowercase());
                let b = if t == self.tab {
                    parts::primary(id_, t.label())
                } else {
                    parts::quiet(id_, t.label())
                };
                b.on_click(move |_, _, cx| {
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
                    .children(self.notice.clone().map(|(text, tone)| {
                        div()
                            .id("task-notice")
                            .test_support()
                            .aria_label(text.clone())
                            .px_2()
                            .text_xs()
                            .truncate()
                            .text_color(tone.hsla(cx))
                            .child(text)
                    })),
            )
            .children(self.stop_button(&sel, cx))
            .child(
                parts::secondary(
                    "task-editor",
                    t!("在编辑器打开", "Open in editor"),
                    cx,
                )
                .tooltip(t!(
                    "用你的编辑器打开这个任务的代码；代码页里开着文件时，停在那个文件你点过或看到的那一行",
                    "Open this task's code in your editor; with a file open in the Code tab, at the line you clicked or are looking at"
                ))
                .on_click(cx.listener(|this, _, _, cx| this.open_in_editor(cx))),
            )
            .child({
                let id = sel.clone();
                // A plain button, not a ghost: in the terminal every key goes to the agent, so
                // this is the way to the diagram from here (#604).
                parts::secondary("task-tree", t!("任务树图", "Task tree"), cx)
                    .tooltip(t!("这棵任务树的方框图", "Box diagram of this task tree"))
                    .on_click(move |_, _, cx| nav::go(Route::Tree { id: id.clone() }, cx))
            })
    }

    /// Stopping was only in the right-click menu (Mac mini 12/22). The same question and call.
    fn stop_button(&self, id: &str, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let d = self.store.read(cx).data();
        let n = d.node(id)?;
        let item = ui_menu(d, n)
            .items()
            .find(|i| i.id == Item::Stop.id() && i.why_disabled.is_none())?
            .clone();
        let page = cx.entity().downgrade();
        let say: Say = Rc::new(move |text, failed, cx| {
            let _ = page.update(cx, |p, cx| p.say(text, failed, cx));
        });
        let (store, task) = (self.store.clone(), id.to_owned());
        let pick: Pick = Rc::new(move |_, window, cx| {
            menu::pick(&say, &store, &task, Item::Stop, window, cx);
        });
        Some(
            parts::secondary("task-stop", Item::Stop.label(), cx)
                .on_click(move |_, window, cx| choose(&item, &pick, window, cx)),
        )
    }
}
