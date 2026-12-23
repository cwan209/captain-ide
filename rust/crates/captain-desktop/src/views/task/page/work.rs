//! The task page's 工作区 tab: the agent's terminal, and its detail and links on the right.

use captain_client::Env;
use gpui_kit::component::resizable::{h_resizable, resizable_panel};
use gpui_kit::component::v_flex;
use gpui_kit::prelude::*;
use gpui_kit::{App, Context, SharedString, TestSupportExt as _, div, px};

use super::super::rows::terminal_title;
use super::super::{empty, side_width, talk_view};
use super::{QUEUED, TaskPage};
use crate::app::nav;
use crate::app::routes::{Route, TaskTab};
use crate::ui::tone::Tone;
use crate::views::asks::view::Cards;

impl TaskPage {
    pub(super) fn work(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let data = self.store.read(cx).data().clone();
        let sel = self.selected(cx);
        let node = data.node(&sel);
        let title = node.map_or_else(String::new, |n| terminal_title(&data, n));
        let queued = node
            .and_then(|n| data.run_of(n))
            .is_some_and(|r| r.state == QUEUED);
        let asked = self
            .plan_asked
            .as_ref()
            .filter(|(id, _)| *id == self.root)
            .map(|(_, at)| *at);
        let state = empty::kind(&data, node, queued, asked);
        let root = self.root.clone();
        let on_review = move |cx: &mut App| {
            nav::go(
                Route::Task {
                    id: root.clone(),
                    tab: TaskTab::Plan,
                },
                cx,
            );
        };
        // The leader stays live (idle) after it submits, so its terminal fills the column: the
        // written plan still needs its way to the Plan tab above it (Mac mini 12/21).
        let mut review_bar = None;
        let term = if let (Some(_), Some(area)) = (&self.pane, &self.area) {
            review_bar = empty::review_bar(&state, on_review, cx);
            div().size_full().child(area.clone()).into_any_element()
        } else {
            let page = cx.entity().downgrade();
            let on_plan = move |cx: &mut App| {
                let _ = page.update(cx, TaskPage::ask_for_plan);
            };
            empty::view(state, on_plan, on_review, cx)
        };
        let main = v_flex()
            .size_full()
            .min_w_0()
            .child(
                div()
                    .id("term-title")
                    .test_support()
                    .aria_label(SharedString::from(title.clone()))
                    .px_2()
                    .py_1()
                    .text_sm()
                    .border_b_1()
                    .border_color(Tone::Border.hsla(cx))
                    .child(title),
            )
            .children(review_bar)
            .children(Cards::section(&self.asks, cx))
            .child(div().flex_1().min_h_0().child(term))
            .children(
                self.talk(cx)
                    .map(|t| talk_view::view(t, &self.input, &cx.entity(), cx)),
            );
        let right = v_flex()
            .size_full()
            .border_l_1()
            .border_color(Tone::Border.hsla(cx))
            // The detail takes what it needs and scrolls past that; the links keep a
            // floor below it (Luke 12/21: a long brief cut the panel off).
            .child(
                div()
                    .id("task-detail-scroll")
                    .flex_shrink(1.)
                    .min_h(px(120.))
                    .overflow_y_scroll()
                    .border_b_1()
                    .border_color(Tone::Border.hsla(cx))
                    .child(self.detail.clone())
                    .test_support(),
            )
            .child(div().flex_1().min_h(px(120.)).child(self.links.clone()));
        // The right column's edge drags; its width is kept for every task page (Luke 12/21).
        h_resizable("task-work")
            .child(resizable_panel().child(main))
            .child(
                resizable_panel()
                    .size(px(self.side))
                    .size_range(px(side_width::MIN)..px(side_width::MAX))
                    .fixed()
                    .child(right),
            )
            .on_resize({
                let detail = self.detail.clone();
                move |state, _, cx| {
                    if let Some(w) = state.read(cx).sizes().get(1).copied() {
                        let file = side_width::path(&Env::from_process().captain_home());
                        side_width::save(&file, f32::from(w));
                        detail.update(cx, |d, cx| d.set_width(f32::from(w), cx));
                    }
                }
            })
    }
}
