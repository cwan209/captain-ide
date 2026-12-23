//! Home: Captain's panel. What waits on the person stands in the tray beside it, which the frame
//! opens here by itself (`views::asks::tray`). The task list is the sidebar's alone: Home showed
//! the same tasks again (Luke 12/21, "左边和右边不是一样的吗"). Along the bottom, the person's own
//! terminal ([`super::shell`]).

use gpui_kit::component::v_flex;
use gpui_kit::prelude::*;
use gpui_kit::{AnyView, App, Entity, MouseButton, Subscription, Window, div};

use super::shell::{self, Dock};
use crate::app::nav;
use crate::app::routes::Route;
use crate::views::captain::view::CaptainPanel;

/// The page for `Route::Home`.
pub fn page(window: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx| Home::new(window, cx)).into()
}

#[allow(missing_debug_implementations)] // holds entities
pub struct Home {
    captain: Entity<CaptainPanel>,
    shell: Entity<Dock>,
    _subs: [Subscription; 2],
}

impl Home {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let shell = shell::dock(cx);
        // Not to the cards: the next letters typed must not answer one.
        let closed = cx.subscribe_in(&shell, window, |this, _, _: &shell::Closed, window, cx| {
            this.captain.update(cx, |c, cx| c.focus(window, cx));
        });
        // Home is for talking to Captain: what is typed on it goes in the box, not to the cards
        // (walk-through 12/23: a number in a sentence answered one).
        let came = cx.observe_in(&nav::navigator(cx), window, |this, nav, window, cx| {
            if *nav.read(cx).current() == Route::Home {
                this.captain.update(cx, |c, cx| c.focus(window, cx));
            }
        });
        let captain = cx.new(|cx| CaptainPanel::new(window, cx));
        captain.update(cx, |c, cx| c.focus(window, cx));
        Self {
            captain,
            shell,
            _subs: [closed, came],
        }
    }
}

impl Render for Home {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .size_full()
            .on_mouse_move(cx.listener(|this, ev, _, cx| {
                this.shell.update(cx, |s, cx| s.drag_to(ev, cx));
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.shell.update(cx, Dock::drop_edge)),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(self.captain.clone()),
            )
            .child(self.shell.clone())
    }
}
