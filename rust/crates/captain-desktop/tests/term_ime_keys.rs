//! Shift + Enter must also reach the input method (Sogou flips to English on a Shift tap it sees
//! alone): the pane sends the key and lets the event go on; Enter, Shift+Tab and letters stop at
//! the pane.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::cell::RefCell;
use std::rc::Rc;

use captain_desktop::term::pane::{Connect, TermPane};
use captain_desktop::term::source::Source;
use gpui_kit::prelude::*;
use gpui_kit::{
    Context, Entity, KeyDownEvent, TestAppContext, Window, base::Root, div, px, size,
    test::TestWindowExt as _,
};

struct Outer {
    pane: Entity<TermPane>,
    seen: Rc<RefCell<Vec<String>>>,
}

impl Render for Outer {
    fn render(&mut self, _w: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let seen = Rc::clone(&self.seen);
        div()
            .size_full()
            .on_key_down(move |ev: &KeyDownEvent, _, _| {
                let k = &ev.keystroke;
                let shift = if k.modifiers.shift { "shift-" } else { "" };
                seen.borrow_mut().push(format!("{shift}{}", k.key));
            })
            .child(self.pane.clone())
    }
}

#[gpui_kit::test]
fn shift_enter_goes_on_to_the_input_method(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let seen = Rc::new(RefCell::new(Vec::new()));
    let got = Rc::clone(&seen);
    let win = cx.open_window(
        size(px(600.), px(300.)),
        |window, cx: &mut Context<Root>| {
            let connect: Connect = Box::new(|_, _| Ok(Source::fed()));
            let pane = cx.new(|cx| TermPane::new("test".into(), connect, cx));
            window.focus(&pane.read(cx).focus_handle().clone(), cx);
            let outer = cx.new(|_| Outer { pane, seen: got });
            Root::new(outer, window, cx)
        },
    );
    cx.update_window(win.into(), |_, w, cx| {
        w.render_frame(cx);
        w.press("enter", cx);
        w.press("shift-enter", cx);
        w.press("shift-tab", cx);
        w.press("a", cx);
    })
    .unwrap();
    assert_eq!(*seen.borrow(), ["shift-enter"]);
}
