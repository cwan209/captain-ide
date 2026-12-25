//! The task page's 工作区 tab: the agent's terminal, and beside it what the task changed (Luke
//! 12/24: whoever goes in there mostly wants to see the code). Its details take the same place, one
//! click away, and come first where there is no code to show or no room for it.

use gpui_kit::component::resizable::{h_resizable, resizable_panel};
use gpui_kit::component::{InteractiveElementExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Div, Entity, Pixels, SharedString, TestSupportExt as _, div, px,
};

use super::super::rows::terminal_title;
use super::super::{empty, side_width, talk_view};
use super::{QUEUED, TaskPage};
use crate::app::nav;
use crate::app::routes::{Route, TaskTab};
use crate::ui::tone::Tone;
use crate::ui::{grip, parts};
use crate::views::asks::view::Cards;
use crate::views::code::live::Watch;
use crate::views::code::view::CodeView;
use crate::{t, tf};

/// What the right column shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Side {
    Code,
    Details,
}

/// Which side the right column is on.
#[derive(Debug)]
pub(super) struct Beside {
    /// The window has room for a terminal and code.
    roomy: bool,
    /// The person's own choice on this page.
    picked: Option<Side>,
    /// Without one: what the first list of changes said. It stays until the person comes back, so
    /// the agent's first edit does not take the details away from under a reader.
    first: Option<Side>,
    /// On screen now.
    now: Side,
}

impl Beside {
    pub(super) const fn new(roomy: bool) -> Self {
        Self {
            roomy,
            picked: None,
            first: None,
            now: Side::Details,
        }
    }

    /// The person is back on the page: it opens like the first time, with what is there today.
    pub(super) const fn again(&mut self) {
        self.first = None;
    }

    /// `changes`: how many files, once known. `ran`: an agent worked here, so there may be some.
    fn side(&mut self, changes: Option<usize>, ran: bool) -> Side {
        self.now = self.picked.or(self.first).unwrap_or_else(|| {
            let code = self.roomy && changes.map_or(ran, |n| n > 0);
            let side = if code { Side::Code } else { Side::Details };
            if changes.is_some() {
                self.first = Some(side);
            }
            side
        });
        self.now
    }
}

impl TaskPage {
    /// The task's changes, one view for this tab and the 代码 tab: the open file, its place and a
    /// comment being written are the same in both.
    pub(super) fn code(&mut self, cx: &mut Context<Self>) -> Entity<CodeView> {
        let id = self.opened.clone();
        self.tabs
            .code
            .get_or_insert_with(|| {
                let code = cx.new(|cx| CodeView::new(id, cx));
                // The first list decides what the right column shows.
                cx.observe(&code, |_, _, cx| cx.notify()).detach();
                code
            })
            .clone()
    }

    pub(super) fn code_on_screen(&self) -> bool {
        self.tab == TaskTab::Code || (self.tab == TaskTab::Work && self.beside.now == Side::Code)
    }

    fn code_watch(&self) -> Watch {
        match self.tab {
            _ if self.away => Watch::Away,
            _ if self.code_on_screen() => Watch::Open,
            TaskTab::Work => Watch::Count,
            _ => Watch::Away,
        }
    }

    /// The person came to a tab, or left: the code is read again, or not any more.
    pub(super) fn watch_code(&self, cx: &mut Context<Self>) {
        if let Some(code) = &self.tabs.code {
            let watch = self.code_watch();
            code.update(cx, |c, cx| c.watch(watch, cx));
        }
    }

    fn show_side(&mut self, side: Side, cx: &mut Context<Self>) {
        self.beside.picked = Some(side);
        self.beside.now = side;
        self.watch_code(cx);
        cx.notify();
    }

    /// The right column: code or details, and the switch between them.
    fn right(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let column = v_flex()
            .size_full()
            .border_l_1()
            .border_color(Tone::Border.hsla(cx));
        let data = self.store.read(cx).data();
        // Work without a repository has files, not changes: the details list them.
        if data.node(&self.root).is_none_or(|n| n.no_repo) {
            self.beside.now = Side::Details;
            return column.child(self.details(cx)).into_any_element();
        }
        let ran = data
            .node(&self.opened)
            .is_some_and(|n| data.run_of(n).is_some());
        let code = self.code(cx);
        let changes = code.read(cx).changes();
        let side = self.beside.side(changes, ran);
        let watch = self.code_watch();
        code.update(cx, |c, cx| {
            c.set_stacked(true, cx);
            c.watch = watch;
        });
        let label = match changes {
            Some(n) if n > 0 => tf!("代码 {n}", "Code {n}"),
            _ => t!("代码", "Code").to_owned(),
        };
        let choice = |id: &'static str, label: SharedString, to: Side| {
            parts::choice(id, label, side == to, cx)
                .on_click(cx.listener(move |this, _, _, cx| this.show_side(to, cx)))
        };
        let switch = h_flex()
            .id("work-side")
            .gap_1()
            .px_2()
            .py_1()
            .border_b_1()
            .border_color(Tone::Border.hsla(cx))
            .child(choice("side-code", label.into(), Side::Code))
            .child(choice(
                "side-details",
                t!("详情", "Details").into(),
                Side::Details,
            ));
        let body = match side {
            Side::Code => code.into_any_element(),
            Side::Details => self.details(cx),
        };
        column
            .child(switch)
            .child(div().flex_1().min_h_0().child(body))
            .into_any_element()
    }

    fn details(&self, cx: &Context<Self>) -> AnyElement {
        v_flex()
            .size_full()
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
            .child(div().flex_1().min_h(px(120.)).child(self.links.clone()))
            .into_any_element()
    }

    pub(super) fn work(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let data = self.store.read(cx).data().clone();
        let sel = self.selected(cx);
        let node = data.node(&sel);
        let check = self.check.clone().filter(|_| self.check_on_screen());
        let title = node.map_or_else(String::new, |n| match check {
            // The bar tells of the agent in the terminal, which is not on screen.
            Some(_) => n.title.clone(),
            None => terminal_title(&data, n),
        });
        let switch = node.and_then(|n| self.front_switch(&data, n, cx));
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
        let checking = check.is_some();
        let term = if let Some(check) = check {
            check.into_any_element()
        } else if let (Some(_), Some(area)) = (&self.pane, &self.area) {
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
                h_flex()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .border_b_1()
                    .border_color(Tone::Border.hsla(cx))
                    .child(
                        div()
                            .id("term-title")
                            .test_support()
                            .aria_label(SharedString::from(title.clone()))
                            .flex_1()
                            .min_w_0()
                            .text_sm()
                            .child(title),
                    )
                    .children(switch),
            )
            .children(review_bar)
            .children(Cards::section(&self.asks, cx))
            .child(div().flex_1().min_h_0().child(term))
            .children(
                self.talk(cx)
                    // Nobody writes to a verifier.
                    .filter(|_| !checking)
                    .map(|t| talk_view::view(t, self.of_eval(cx), &self.input, &cx.entity(), cx)),
            );
        self.side_by_side(main, cx)
    }

    /// `main` and the right column, with the line between them.
    fn side_by_side(&mut self, main: Div, cx: &mut Context<Self>) -> Div {
        let right = self.right(cx);
        // The edge between them drags; the width is kept for every task page (Luke 12/21).
        let split = h_resizable("task-work")
            .with_state(&self.split)
            .with_handle_appearance(grip::appearance())
            .child(
                resizable_panel()
                    .size_range(px(side_width::TERMINAL_MIN)..Pixels::MAX)
                    .child(main),
            )
            .child(
                resizable_panel()
                    .size(px(self.side))
                    .size_range(px(side_width::MIN)..px(side_width::MAX))
                    .child(right),
            )
            .on_resize({
                let detail = self.detail.clone();
                move |state, _, cx| {
                    if let Some(w) = state.read(cx).sizes().get(1).copied() {
                        if let Some(f) = cx.try_global::<side_width::File>() {
                            side_width::save(&f.0, f32::from(w));
                        }
                        detail.update(cx, |d, cx| d.set_width(f32::from(w), cx));
                    }
                }
            });
        div()
            .relative()
            .size_full()
            .child(split)
            .children(self.width_reset(cx))
    }

    /// A double click on the line goes back to the default width. gpui-kit's group has no such
    /// thing, so this lies over its line and lets a drag through.
    fn width_reset(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let width = self.split.read(cx).sizes().get(1).copied()?;
        let edge = div()
            .id("task-work-edge")
            .absolute()
            .top_0()
            .bottom_0()
            .right(width - px(4.))
            .w(px(9.))
            .on_double_click(cx.listener(|this, _, window, cx| {
                let window_width = f32::from(window.viewport_size().width);
                let width = side_width::fit(side_width::DEFAULT, window_width);
                this.split.update(cx, |s, cx| {
                    s.resize_panel(1, px(width), window, cx);
                });
                if let Some(f) = cx.try_global::<side_width::File>() {
                    side_width::save(&f.0, side_width::DEFAULT);
                }
                this.detail.update(cx, |d, cx| d.set_width(width, cx));
                cx.notify();
            }))
            .test_support();
        Some(edge)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_comes_first_where_there_is_some() {
        let mut b = Beside::new(true);
        // An agent worked here: its list is on the way.
        assert_eq!(b.side(None, true), Side::Code);
        assert_eq!(b.side(Some(0), true), Side::Details);
        // Its first edit does not take the details away.
        assert_eq!(b.side(Some(2), true), Side::Details);
        b.again();
        assert_eq!(b.side(Some(2), true), Side::Code);
        b.picked = Some(Side::Details);
        b.again();
        assert_eq!(b.side(Some(2), true), Side::Details);
    }

    #[test]
    fn details_come_first_before_any_work_and_without_room() {
        assert_eq!(Beside::new(true).side(None, false), Side::Details);
        assert_eq!(Beside::new(false).side(Some(3), true), Side::Details);
    }
}
