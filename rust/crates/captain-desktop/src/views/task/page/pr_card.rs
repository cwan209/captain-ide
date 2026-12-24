//! From a failure in the PR strip to its card on this page.

use gpui_kit::{Context, Entity, Window};

use super::TaskPage;
use crate::app::nav;
use crate::app::routes::{Route, TaskTab};
use crate::views::task::prs_failed::ShowCard;
use crate::views::task::prs_view::PrStrip;

impl TaskPage {
    pub(super) fn show_card(
        &mut self,
        _: &Entity<PrStrip>,
        ev: &ShowCard,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let to = Route::Task {
            id: self.opened.clone(),
            tab: TaskTab::Work,
        };
        nav::go(to, cx);
        let ev = ev.clone();
        // Coming to the tab hands the keyboard to the terminal, one round later: after that.
        cx.defer_in(window, move |_, window, cx| {
            cx.defer_in(window, move |this, window, cx| {
                this.asks.update(cx, |a, cx| {
                    a.come_to(&ev.ask_id, ev.button.as_ref(), window, cx);
                });
            });
        });
    }
}
