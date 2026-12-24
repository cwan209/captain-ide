//! Home: Captain's panel. What waits on the person stands in the tray beside it, which the frame
//! opens here by itself (`views::asks::tray`). The task list is the sidebar's alone: Home showed
//! the same tasks again (Luke 12/21, "左边和右边不是一样的吗"). A file opened from the chat stands
//! beside it ([`super::beside`]), or over it in a narrow window. Along the bottom, the person's own
//! terminal ([`super::shell`]).

use gpui_kit::base::Root;
use gpui_kit::component::resizable::{ResizableState, h_resizable, resizable_panel};
use gpui_kit::component::{WindowExt as _, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, AnyView, App, Entity, Focusable as _, KeyDownEvent, MouseButton, Subscription,
    Window, canvas, div, px,
};

use super::beside::{self, Beside};
use super::beside_width;
use super::shell::{self, Dock};
use crate::app::nav;
use crate::app::routes::Route;
use crate::views::captain::mode;
use crate::views::captain::view::{CaptainPanel, LinkFollowed};

/// The page for `Route::Home`.
pub fn page(window: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx| Home::new(window, cx)).into()
}

#[allow(missing_debug_implementations)] // holds entities
pub struct Home {
    captain: Entity<CaptainPanel>,
    shell: Entity<Dock>,
    beside: Entity<Beside>,
    /// Where the edge between the chat and the file is.
    split: Entity<ResizableState>,
    /// How wide this page was laid out.
    width: f32,
    /// A file lies over the chat: there is no room beside it.
    covered: bool,
    _subs: [Subscription; 5],
}

/// Gives the chat box the keyboard, but not from an open dialog, and nobody has it when the app came
/// here by itself: the person may still be typing for the page that closed.
fn hand_keys(captain: &Entity<CaptainPanel>, window: &mut Window, cx: &mut App) {
    // A window still being built has no root, and so no dialogs to ask about.
    let built = window.root::<Root>().flatten().is_some();
    if built && window.has_active_dialog(cx) {
        return;
    }
    if nav::navigator(cx).read(cx).by_itself() {
        window.blur(cx);
    } else {
        captain.update(cx, |c, cx| c.focus(window, cx));
    }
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
                if this.covered {
                    window.focus(&this.beside.focus_handle(cx), cx);
                } else {
                    hand_keys(&this.captain, window, cx);
                }
            }
        });
        // ⌘J, or a new task's words: the chat is asked for.
        let wanted = cx.observe_global::<mode::Wanted>(|this, cx| {
            if this.covered {
                this.beside.update(cx, Beside::close);
            }
        });
        let beside = beside::beside(cx);
        let opened = cx.observe_in(&beside, window, |this, _, window, cx| {
            this.place_keys(window, cx);
            if this.beside.read(cx).is_open() {
                this.type_on(window, cx);
            }
            cx.notify();
        });
        let captain = cx.new(|cx| CaptainPanel::new(window, cx));
        // A file that is gone or came up in another app left the keys nowhere: the next words typed
        // were lost.
        let followed =
            cx.subscribe_in(&captain, window, |this, _, _: &LinkFollowed, window, cx| {
                this.type_on(window, cx);
            });
        hand_keys(&captain, window, cx);
        Self {
            captain,
            shell,
            beside,
            split: cx.new(|_| ResizableState::default()),
            width: f32::from(window.viewport_size().width),
            covered: false,
            _subs: [closed, came, opened, wanted, followed],
        }
    }

    /// The keys go on where they were, but not to a chat that is covered, nor to a file that is gone.
    fn place_keys(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let open = self.beside.read(cx).is_open();
        let covers = open && !beside_width::roomy(self.width);
        let was = std::mem::replace(&mut self.covered, covers);
        if *nav::navigator(cx).read(cx).current() != Route::Home {
            return;
        }
        let focus = self.beside.read(cx).focus_handle(cx);
        if covers && !was {
            window.focus(&focus, cx);
        } else if !covers && (was || !open && focus.contains_focused(window, cx)) {
            self.captain.update(cx, |c, cx| c.focus(window, cx));
        }
    }

    /// The click on a link gave the keyboard to the words around it: the message box has it again.
    fn type_on(&self, window: &mut Window, cx: &mut Context<Self>) {
        let beside = self.beside.read(cx);
        let elsewhere = beside.focus_handle(cx).contains_focused(window, cx)
            || self.shell.read(cx).has_keys(window, cx);
        let here = *nav::navigator(cx).read(cx).current() == Route::Home;
        if here && !self.covered && !elsewhere {
            self.captain.update(cx, |c, cx| c.focus(window, cx));
        }
    }

    /// Esc that nothing in the chat or the file wanted closes the file.
    fn key_down(&mut self, ev: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if ev.keystroke.key == "escape" && self.beside.read(cx).is_open() {
            cx.stop_propagation();
            self.beside.update(cx, Beside::close);
        }
    }

    /// Takes the page's width each time it is laid out: whether the file has room depends on it.
    fn measured(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let (this, before) = (cx.entity().downgrade(), self.width);
        canvas(
            move |bounds, window, cx| {
                let width = f32::from(bounds.size.width);
                if (width - before).abs() >= 1. {
                    // A redraw asked for while drawing is dropped.
                    window.defer(cx, move |window, cx| {
                        let _ = this.update(cx, |s, cx| {
                            s.width = width;
                            // Its own width again, or half the page, also after the cards made room:
                            // the split only ever shrinks what it was given first.
                            s.split = cx.new(|_| ResizableState::default());
                            s.place_keys(window, cx);
                            cx.notify();
                        });
                    });
                }
            },
            |_, (), _, _| {},
        )
        .absolute()
        .size_full()
    }

    /// The chat, and the file beside it. The edge between them drags.
    fn main(&self, cx: &Context<Self>) -> AnyElement {
        let beside = self.beside.read(cx);
        if self.covered {
            return self.beside.clone().into_any_element();
        }
        let width = beside.is_open().then_some(beside.width());
        let chat = resizable_panel()
            .size_range(px(beside_width::CHAT_MIN.min(self.width))..gpui_kit::Pixels::MAX)
            .child(self.captain.clone());
        h_resizable("home-beside")
            .with_state(&self.split)
            .child(chat)
            .when_some(width, |group, own| {
                group.child(
                    resizable_panel()
                        .fixed()
                        .size(px(beside_width::fit(own, self.width)))
                        .size_range(px(beside_width::MIN)..px(beside_width::most(self.width)))
                        .child(self.beside.clone()),
                )
            })
            .on_resize({
                let beside = self.beside.clone();
                move |state, _, cx| {
                    if let Some(w) = state.read(cx).sizes().get(1).copied() {
                        beside.update(cx, |b, cx| b.set_width(f32::from(w), cx));
                    }
                }
            })
            .into_any_element()
    }
}

impl Render for Home {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .size_full()
            .on_key_down(cx.listener(Self::key_down))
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
                    .relative()
                    .child(self.measured(cx))
                    .child(self.main(cx)),
            )
            .child(self.shell.clone())
    }
}
