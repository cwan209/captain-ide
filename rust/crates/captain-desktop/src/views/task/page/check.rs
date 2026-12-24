//! The check of the task's work in the terminal's place: open by itself for whoever comes to the
//! page while a verifier works, one click away at any other time.

use gpui_kit::component::h_flex;
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, Window};

use super::TaskPage;
use crate::app::routes::TaskTab;
use crate::store::model::{Data, Node};
use crate::t;
use crate::ui::parts;
use crate::ui::status_ring::{Ring, StatusRing};
use crate::views::check::entries;
use crate::views::check::view::CheckView;

/// Whether the check covers the terminal.
#[derive(Debug, Default)]
pub(super) struct Front {
    /// The person's own choice on this page.
    picked: Option<bool>,
    /// Without one: whether a check went on when they came. It stays until they come back: a check
    /// that starts or ends takes nothing away from under a reader, or someone typing.
    first: Option<bool>,
}

impl Front {
    fn check(&self) -> bool {
        self.picked.or(self.first).unwrap_or(false)
    }

    /// The person is back on the page.
    pub(super) fn again(&mut self) {
        *self = Self::default();
    }
}

impl TaskPage {
    /// The page's task has its data: what does it open with?
    pub(super) fn check_changed(&mut self, data: &Data, cx: &mut Context<Self>) {
        // In verify without a verifier: the check commands run, or the person has a verdict to read.
        let verify = data
            .node(&self.opened)
            .is_some_and(|n| n.intent == "verify");
        let going_on = verify || entries::going_on(data, &self.opened);
        self.front.first.get_or_insert(going_on);
        self.watch_check(cx);
        if let Some(check) = &self.check {
            check.update(cx, CheckView::changed);
        }
    }

    pub(super) fn check_on_screen(&self) -> bool {
        !self.away && self.tab == TaskTab::Work && self.front.check()
    }

    /// Follows the check while it is on screen, and only then.
    pub(super) fn watch_check(&mut self, cx: &mut Context<Self>) {
        let on = self.check_on_screen();
        if on && self.check.is_none() {
            let (store, id) = (self.store.clone(), self.opened.clone());
            self.check = Some(cx.new(|cx| CheckView::new(store, id, cx)));
        }
        if let Some(check) = &self.check {
            check.update(cx, |c, cx| c.show(on, cx));
        }
    }

    fn show_check(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.front.picked = Some(on);
        self.watch_check(cx);
        self.focus_terminal(window, cx);
        cx.notify();
    }

    /// Agent or check, where there is a check.
    pub(super) fn front_switch(
        &self,
        data: &Data,
        n: &Node,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let on = self.front.check();
        let going_on = entries::going_on(data, &n.id);
        if !on && !going_on && !entries::any(data, n) && n.intent != "verify" {
            return None;
        }
        let choice = |id: &'static str, label: &'static str, to: bool| {
            parts::choice(id, label, on == to, cx)
                .on_click(cx.listener(move |this, _, window, cx| this.show_check(to, window, cx)))
        };
        let row = h_flex()
            .id("work-front")
            .flex_none()
            .gap_1()
            .child(choice("front-agent", "Agent", false))
            .child(choice("front-check", t!("验收", "Verification"), true))
            .when(going_on, |d| {
                d.child(StatusRing::new("front-ring", Ring::Running))
            });
        Some(row.into_any_element())
    }
}
