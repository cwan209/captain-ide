//! ⌘F over a pane: a small bar at the top right. Typing jumps to the newest match, ⏎ steps to
//! older ones, ⇧⏎ to newer ones, Esc closes and gives the keyboard back to the terminal. The
//! search itself is `term/search.rs`.
//!
//! A program on the alternate screen (Claude's full-screen mode) scrolls its own text, so what is
//! out of sight is not in the terminal at all. The bar says so: silent, "nothing found" read as
//! "it was never said" (C19, Mac mini 12/22).

use alacritty_terminal::term::TermMode;
use gpui_kit::TestSupportExt as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Entity, KeyDownEvent, Subscription, Window, div, px};

use super::{Shared, TermPane};
use crate::t;
use crate::term::search::Step;
use crate::term::source::Source;
use crate::ui::tone::Tone;

#[derive(Debug)]
pub struct FindBar {
    pub input: Entity<InputState>,
    /// No match for the current query: the bar says so.
    pub missing: bool,
    _sub: Subscription,
}

/// What the search can't reach, and where to search instead.
fn reach(sh: &Shared) -> Option<&'static str> {
    if !sh.screen.mode().contains(TermMode::ALT_SCREEN) {
        return None;
    }
    // An agent's run is Claude: its own search covers the whole conversation.
    let claude = matches!(sh.source, Some(Source::Run { .. })) && !sh.ended;
    Some(if claude {
        t!(
            "只搜眼前这一屏。搜整段对话：点一下终端，按 ⌃O，再按 /",
            "Searches only what is on screen. For the whole conversation: click the terminal, press ⌃O, then /"
        )
    } else {
        t!("只搜眼前这一屏", "Searches only what is on screen")
    })
}

impl TermPane {
    pub(super) fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.find.is_none() {
            let input = cx.new(|cx| InputState::new(window, cx).placeholder(t!("查找", "Find")));
            let sub =
                cx.subscribe_in(
                    &input,
                    window,
                    |this, input, ev: &InputEvent, _w, cx| match ev {
                        InputEvent::Change => {
                            let query = input.read(cx).value().to_string();
                            this.find_query(&query, cx);
                        }
                        InputEvent::PressEnter { shift, .. } => {
                            let step = if *shift { Step::Newer } else { Step::Older };
                            this.find_step(step, cx);
                        }
                        InputEvent::Focus | InputEvent::Blur => {}
                    },
                );
            self.find = Some(FindBar {
                input,
                missing: false,
                _sub: sub,
            });
        }
        if let Some(bar) = &self.find {
            bar.input.update(cx, |s, cx| s.focus(window, cx));
        }
        cx.notify();
    }

    pub(super) fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.find = None;
        self.shared.borrow_mut().search.set_query("");
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn find_query(&mut self, query: &str, cx: &mut Context<Self>) {
        self.shared.borrow_mut().search.set_query(query);
        self.find_step(Step::Older, cx);
    }

    fn find_step(&mut self, step: Step, cx: &mut Context<Self>) {
        let mut guard = self.shared.borrow_mut();
        let sh = &mut *guard;
        let found = sh.search.step(&mut sh.screen, step).is_some();
        let asked = !sh.search.query().is_empty();
        drop(guard);
        if let Some(bar) = &mut self.find {
            bar.missing = asked && !found;
        }
        cx.notify();
    }

    pub(super) fn render_find(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let bar = self.find.as_ref()?;
        Some(
            div()
                .id("term-find")
                .test_support()
                .aria_label(t!("查找", "Find"))
                .absolute()
                .top(px(4.))
                .right(px(8.))
                .w(px(260.))
                .flex()
                .flex_col()
                .gap(px(2.))
                .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                    if ev.keystroke.key == "escape" {
                        this.close_find(window, cx);
                        cx.stop_propagation();
                    }
                }))
                .child(Input::new(&bar.input))
                .when(bar.missing, |d| {
                    d.child(
                        div()
                            .id("term-find-missing")
                            .test_support()
                            .px_2()
                            .text_xs()
                            .bg(Tone::Surface.hsla(cx))
                            .child(t!("没有找到", "Nothing found")),
                    )
                })
                .children(reach(&self.shared.borrow()).map(|text| {
                    div()
                        .id("term-find-reach")
                        .test_support()
                        .aria_label(text)
                        .px_2()
                        .text_xs()
                        .bg(Tone::Surface.hsla(cx))
                        .text_color(Tone::Muted.hsla(cx))
                        .child(text)
                }))
                .into_any_element(),
        )
    }
}
